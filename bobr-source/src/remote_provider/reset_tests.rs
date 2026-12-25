//! Exercise real HTTPS resets through the scheduler and the run-scoped URL cache.
use super::*;
use crate::{
    NamedContentProvider, NamedMappingProvider, NetworkEvent, NetworkEventKind, NetworkEventSink,
    NetworkLimits, NetworkScheduler, ScheduledRepositoryTransport, SecondaryResolver,
};
use bobr_core::CancellationToken;
use bobr_repo::{
    BuildIndex, BuildIndexHash, Compression, FsFileList, FsFileListHash, HttpTransport, Master,
    ObjectList, ObjectListHash, RepositoryTlsConfig, ReuseIndex, ReuseIndexHash, Slot, TrustedKeys,
    encode_fs_file, encode_object,
};
use bobr_store::fs_tree::FsTreeEntry;
use ed25519_dalek::SigningKey;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::{self, pki_types::pem::PemObject};
use url::Url;

const CA: &[u8] = include_bytes!("../../../bobr-repo/src/testdata/transport-ca.pem");
const CERT: &[u8] = include_bytes!("../../../bobr-repo/src/testdata/transport-server.pem");
const KEY: &[u8] = include_bytes!("../../../bobr-repo/src/testdata/transport-server-key.pem");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reset {
    BeforeHeaders,
    DuringBody,
    Always,
}

#[derive(Debug, Default)]
struct FileEvents {
    first_byte: Notify,
    events: Mutex<Vec<NetworkEventKind>>,
}

impl NetworkEventSink for FileEvents {
    fn event(&self, event: NetworkEvent) {
        if event.url.contains("/f/") {
            if matches!(
                event.kind,
                NetworkEventKind::Progress {
                    attempt: 1,
                    bytes: 1,
                    ..
                }
            ) {
                self.first_byte.notify_one();
            }
            self.events.lock().unwrap().push(event.kind);
        }
    }
}

struct Repository {
    routes: HashMap<String, Vec<u8>>,
    file: FsFileHash,
    records: [(BuildKey, ObjectHash); 2],
}

fn repository(temp: &std::path::Path, base: &Url, signing: &SigningKey) -> Repository {
    let source = temp.join("source");
    let encoded = temp.join("encoded");
    std::fs::write(&source, b"shared payload").unwrap();
    let file = encode_fs_file(&source, Compression::Zstd, &encoded).unwrap();
    let file_path = format!("/f/{file}");
    let mut routes = HashMap::new();
    routes.insert(file_path, std::fs::read(encoded).unwrap());

    let keys = [BuildKey::from_bytes([1; 32]), BuildKey::from_bytes([2; 32])];
    let records = keys.map(|key| {
        let manifest = temp.join(format!("{key}.jsonl"));
        let encoded = temp.join(format!("{key}.cbor"));
        FsTreeManifest::from_entries(vec![
            FsTreeEntry::Directory {
                path: String::new(),
                uid: 0,
                gid: 0,
                mode: 0o755,
            },
            FsTreeEntry::File {
                path: key.to_string(),
                hash: file,
            },
        ])
        .unwrap()
        .write_canonical(&manifest)
        .unwrap();
        let hash = encode_object(&manifest, Compression::Zstd, &encoded).unwrap();
        routes.insert(format!("/o/{hash}"), std::fs::read(encoded).unwrap());
        (key, hash)
    });
    let builds = BuildIndex::encode(&records).unwrap();
    let objects = ObjectList::encode(records.map(|(_, hash)| hash));
    let files = FsFileList::encode([file]);
    let slot = Slot {
        serial: 1,
        build: BuildIndexHash::digest(&builds),
        reuse: ReuseIndexHash::digest(&ReuseIndex::encode(&[]).unwrap()),
        object_list: ObjectListHash::digest(&objects),
        file_list: FsFileListHash::digest(&files),
        retain_until: None,
    };
    routes.insert(format!("/b/{}", slot.build), builds);
    routes.insert(format!("/lo/{}", slot.object_list), objects);
    routes.insert(format!("/lf/{}", slot.file_list), files);

    let master = Master::new(None, base.clone(), vec![slot]).unwrap();
    routes.insert("/master".to_owned(), master.sign(b"key", signing).unwrap());
    Repository {
        routes,
        file,
        records,
    }
}

async fn serve(
    listener: TcpListener,
    repo: &Repository,
    reset: Reset,
    events: &FileEvents,
    gets: &mut u32,
) {
    let file_path = format!("/f/{}", repo.file);
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        rustls::pki_types::CertificateDer::pem_slice_iter(CERT)
            .collect::<Result<_, _>>()
            .unwrap(),
        rustls::pki_types::PrivateKeyDer::from_pem_slice(KEY).unwrap(),
    )
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = acceptor.accept(socket).await.unwrap();
        let mut request = BufReader::new(&mut socket).lines();
        let line = request.next_line().await.unwrap().unwrap();
        let path = line
            .strip_prefix("GET ")
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        while !request.next_line().await.unwrap().unwrap().is_empty() {}
        if path == file_path {
            *gets += 1;
            if reset == Reset::Always || (*gets == 1 && reset == Reset::BeforeHeaders) {
                socket.get_ref().0.set_zero_linger().unwrap();
                continue;
            }
        }
        let body = &repo.routes[path];
        let (mime, cache) = match path {
            "/master" => ("application/cose; cose-type=\"cose-sign1\"", "no-cache"),
            _ => {
                let mime = if path.starts_with("/o/") {
                    "application/vnd.bobr.repository-object+cbor"
                } else if path == file_path {
                    "application/vnd.bobr.repository-fs-file+cbor"
                } else {
                    "application/octet-stream"
                };
                (mime, "public, max-age=31536000, immutable")
            }
        };
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: {cache}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(headers.as_bytes()).await.unwrap();
        if path == file_path && *gets == 1 && reset == Reset::DuringBody {
            socket.write_all(&body[..1]).await.unwrap();
            socket.flush().await.unwrap();
            // Do not race delivery of the headers or the partial body.
            events.first_byte.notified().await;
            socket.get_ref().0.set_zero_linger().unwrap();
            continue;
        }
        socket.write_all(body).await.unwrap();
        socket.shutdown().await.unwrap();
    }
}

async fn check_reset(reset: Reset) {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("https://{}/", listener.local_addr().unwrap())).unwrap();
    let signing = SigningKey::from_bytes(&[7; 32]);
    let repo = repository(temp.path(), &base, &signing);
    let keys = repo.records.map(|(key, _)| key);
    let tls = RepositoryTlsConfig::from_ca_bundle_pem(CA).unwrap();
    let events = Arc::new(FileEvents::default());
    let policy = crate::http::HttpRetryPolicy::instant();
    let scheduled = ScheduledRepositoryTransport::new(
        "remote",
        Arc::new(HttpTransport::anonymous(&tls).unwrap()),
        NetworkScheduler::new(
            NetworkLimits {
                max_connections: 4,
                per_host_default: 4,
                per_host: Default::default(),
            },
            CancellationToken::new().unwrap(),
        ),
        events.clone(),
    )
    .with_policy(policy);
    let reader = RepositoryReader::new(
        base.join("master").unwrap(),
        TrustedKeys::new([(b"key".to_vec(), signing.verifying_key())]).unwrap(),
        &temp.path().join("cache"),
        Arc::new(scheduled),
    )
    .unwrap();
    let backend = RemoteRepositoryBackend::new("remote", reader);
    let root = temp.path().join("working");
    std::fs::create_dir(&root).unwrap();
    let working = Store::create(&root).unwrap();
    let resolver = SecondaryResolver::new(
        working.clone(),
        vec![NamedMappingProvider::new(
            "remote",
            Arc::new(RemoteMappingProvider::new(backend.clone())),
        )],
        vec![NamedContentProvider::new(
            "remote",
            Arc::new(RemoteContentProvider::new(
                backend,
                working.clone(),
                RuntimeProvider::host(),
                LocalIoScheduler::new(2, CancellationToken::new().unwrap()).unwrap(),
            )),
        )],
    )
    .unwrap();

    let mut gets = 0;
    let results = tokio::select! {
        _ = serve(listener, &repo, reset, &events, &mut gets) => unreachable!(),
        result = resolver.resolve_builds(&keys) => result.unwrap(),
        _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("resolution stalled"),
    };
    let events = events.events.lock().unwrap();
    assert_eq!(results.len(), 2);
    if reset == Reset::Always {
        assert_eq!(gets, policy.attempts, "{events:?}");
        assert!(results.iter().all(|result| result.resolved.is_none()));
        assert!(!working.fs_file_path(repo.file).exists());
        assert!(
            matches!(events.last(), Some(NetworkEventKind::Failed { attempt, .. }) if *attempt == policy.attempts)
        );
    } else {
        assert_eq!(gets, 2, "{events:?}");
        for (result, (_, hash)) in results.into_iter().zip(repo.records) {
            let hit = result.resolved.unwrap();
            assert_eq!(hit.object_hash, hash);
            assert_eq!(hit.content_sources, ["remote"]);
            assert!(working.object_is_complete(hash).unwrap());
        }
        working.verify_fs_file(repo.file).unwrap();
    }
}

#[tokio::test]
async fn shared_file_reset_before_headers() {
    check_reset(Reset::BeforeHeaders).await;
}

#[tokio::test]
async fn shared_file_reset_during_body() {
    check_reset(Reset::DuringBody).await;
}

#[tokio::test]
async fn persistent_resets_share_one_retry_budget() {
    check_reset(Reset::Always).await;
}
