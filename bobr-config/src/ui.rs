mod terminal;

use crate::GENERATING;
use crate::config::{
    Config, EditValue, EnumSpec, Node, OptionalScalar, Options, optional_payload, read_editor_data,
    record_field, set_record_field, some,
};
use cursive::align::HAlign;
use cursive::event::{Event, EventResult, EventTrigger, Key};
use cursive::theme::{BorderStyle, Color, ColorStyle, Effect, PaletteColor};
use cursive::traits::*;
use cursive::utils::{
    lines::simple::{simple_prefix, simple_suffix},
    markup::StyledString,
};
use cursive::view::Margins;
use cursive::views::{
    Button, Canvas, Checkbox, Dialog, DummyView, EditView, LinearLayout, OnEventView, OnLayoutView,
    PaddedView, SelectView, TextView,
};
use cursive::{Cursive, CursiveRunnable, View};
use indicatif::ProgressStyle;
use nickel_lang_core::eval::value::NickelValue;
use nickel_lang_core::pretty::{enum_tag_quoted, ident_quoted};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

#[derive(Clone)]
struct Row {
    path: Vec<PathPart>,
    node: Arc<Node>,
    name: String,
    value: Option<EditValue>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum PathKey {
    Field(String),
    Index(usize),
}

#[derive(Clone)]
struct PathPart {
    key: PathKey,
    optional: bool,
}

struct Session {
    config: Config,
    saved: NickelValue,
    definitions: NickelValue,
    options: Options,
    expanded: HashSet<Vec<PathKey>>,
    written: Vec<PathBuf>,
    generation: Arc<Mutex<Option<Generation>>>,
}

struct Generation {
    started: Instant,
    worker: JoinHandle<Result<SaveResult, String>>,
}

struct SaveResult {
    profile: String,
    edit: Option<(Vec<PathPart>, Option<Options>)>,
    outputs: Result<Vec<PathBuf>, String>,
}

fn field_or_item<'a>(record: &'a NickelValue, key: &PathKey) -> Option<&'a NickelValue> {
    match key {
        PathKey::Field(name) => record_field(record, name),
        PathKey::Index(index) => record.as_array()?.into_opt()?.array.get(*index),
    }
}

fn lookup<'a>(record: &'a NickelValue, path: &[PathPart]) -> Option<&'a NickelValue> {
    let (last, parents) = path.split_last()?;
    let parent = parents.iter().try_fold(record, |record, part| {
        let value = field_or_item(record, &part.key)?;
        if part.optional {
            optional_payload(value)
        } else {
            Some(value)
        }
    })?;
    field_or_item(parent, &last.key)
}

fn update(record: &mut NickelValue, path: &[PathPart], definition: Option<NickelValue>) {
    let (part, rest) = path.split_first().expect("option path is nonempty");
    let replacement = if rest.is_empty() {
        definition
    } else {
        let existing = field_or_item(record, &part.key).and_then(|value| {
            if part.optional {
                optional_payload(value)
            } else {
                Some(value)
            }
        });
        if existing.is_none() && definition.is_none() {
            return;
        }
        let mut child = existing.cloned().unwrap_or_else(NickelValue::empty_record);
        update(&mut child, rest, definition);
        if part.optional {
            Some(some(child))
        } else if matches!(part.key, PathKey::Field(_))
            && child.as_record().is_some_and(|fields| fields.is_empty())
        {
            None
        } else {
            Some(child)
        }
    };
    match &part.key {
        PathKey::Field(name) => set_record_field(record, name, replacement),
        PathKey::Index(index) => {
            let mut items = array_items(record);
            items[*index] = replacement.expect("array items are edited or removed from the array");
            *record = array_value(items);
        }
    }
}

fn array_items(value: &NickelValue) -> Vec<NickelValue> {
    value
        .as_array()
        .expect("expected an array")
        .into_opt()
        .into_iter()
        .flat_map(|data| data.array.iter().cloned())
        .collect()
}

fn array_value(items: Vec<NickelValue>) -> NickelValue {
    NickelValue::array_posless(items.into_iter().collect(), Vec::new())
}

fn path_keys(path: &[PathPart]) -> impl Iterator<Item = &PathKey> {
    path.iter().map(|part| &part.key)
}

fn option_at<'a, 'p>(
    options: &'a Options,
    mut path: impl Iterator<Item = &'p PathKey>,
) -> Option<&'a Node> {
    let PathKey::Field(name) = path.next()? else {
        return None;
    };
    path.try_fold(options.get(name)?.as_ref(), |node, key| match (node, key) {
        (
            Node::Section { children, .. }
            | Node::OptionalRecord {
                children: Some(children),
                ..
            },
            PathKey::Field(name),
        ) => children.get(name).map(Arc::as_ref),
        (Node::Array(array), PathKey::Index(index)) => array.children.get(*index).map(Arc::as_ref),
        _ => None,
    })
}

fn update_profile(
    profile: &mut NickelValue,
    options: &Options,
    path: &[PathPart],
    value: Option<NickelValue>,
) -> Result<(), String> {
    for (depth, part) in path.iter().enumerate() {
        if matches!(part.key, PathKey::Index(_)) && lookup(profile, &path[..depth]).is_none() {
            let Some(Node::Array(array)) = option_at(options, path_keys(&path[..depth])) else {
                unreachable!("array index must have an array parent");
            };
            update(
                profile,
                &path[..depth],
                Some(read_editor_data(array.value.clone())?),
            );
        }
    }
    update(profile, path, value);
    Ok(())
}

fn has_children(node: &Node) -> bool {
    match node {
        Node::Section { children, .. }
        | Node::OptionalRecord {
            children: Some(children),
            ..
        } => !children.is_empty(),
        Node::Array(array) => !array.children.is_empty(),
        _ => false,
    }
}

fn append_rows(
    rows: &mut Vec<Row>,
    options: &Options,
    path: &[PathPart],
    definitions: &NickelValue,
    expanded: &HashSet<Vec<PathKey>>,
) {
    for (name, node) in options {
        append_row(
            rows,
            path,
            PathKey::Field(name.clone()),
            node,
            definitions,
            expanded,
        );
    }
}

fn append_row(
    rows: &mut Vec<Row>,
    path: &[PathPart],
    key: PathKey,
    node: &Arc<Node>,
    definitions: &NickelValue,
    expanded: &HashSet<Vec<PathKey>>,
) {
    let mut child = path.to_vec();
    child.push(PathPart {
        key,
        optional: matches!(
            node.as_ref(),
            Node::OptionalRecord { .. } | Node::OptionalScalar { .. }
        ),
    });
    if has_children(node) && expanded.contains(&path_keys(&child).cloned().collect::<Vec<_>>()) {
        match node.as_ref() {
            Node::Section { children, .. }
            | Node::OptionalRecord {
                children: Some(children),
                ..
            } => {
                append_rows(rows, children, &child, definitions, expanded);
            }
            Node::Array(array) => {
                for (index, item) in array.children.iter().enumerate() {
                    append_row(
                        rows,
                        &child,
                        PathKey::Index(index),
                        item,
                        definitions,
                        expanded,
                    );
                }
            }
            _ => (),
        }
        return;
    }

    let name = path_keys(&child)
        .map(|key| match key {
            PathKey::Field(name) if name.chars().any(char::is_control) => format!("{name:?}"),
            PathKey::Field(name) => ident_quoted(name.as_str()),
            PathKey::Index(index) => index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".");
    let value = match node.as_ref() {
        Node::Option(spec) => Some(
            lookup(definitions, &child)
                .and_then(EditValue::from_nickel)
                .unwrap_or_else(|| spec.value.clone()),
        ),
        Node::OptionalScalar {
            state: OptionalScalar::Set(value),
            ..
        } => Some(
            lookup(definitions, &child)
                .and_then(optional_payload)
                .and_then(EditValue::from_nickel)
                .unwrap_or_else(|| value.clone()),
        ),
        _ => None,
    };
    rows.push(Row {
        path: child,
        node: Arc::clone(node),
        name,
        value,
    });
}

fn shorten_end(text: &str, width: usize) -> String {
    if simple_prefix(text, width).length == text.len() {
        text.to_owned()
    } else if width == 0 {
        String::new()
    } else {
        let prefix = simple_prefix(text, width - 1);
        format!("{}…", &text[..prefix.length])
    }
}

fn string_preview(text: &str, width: usize) -> String {
    let quoted = format!("{text:?}");
    if simple_prefix(&quoted, width).length == quoted.len() {
        return quoted;
    }
    if width < 3 {
        return shorten_end(&quoted, width.min(1));
    }

    // Cut the original string so the preview never splits an escape sequence.
    let mut available = width - 3;
    loop {
        let prefix = simple_prefix(text, available);
        if prefix.width == 0 {
            return "\"\"…".to_owned();
        }
        let preview = format!("{:?}…", &text[..prefix.length]);
        if simple_prefix(&preview, width).length == preview.len() {
            return preview;
        }
        available = prefix.width - 1;
    }
}

fn enum_label(tag: &str) -> String {
    if tag.is_empty() || tag.chars().any(char::is_control) {
        format!("{tag:?}")
    } else {
        enum_tag_quoted(tag)
    }
}

fn row_label(row: &Row, width: usize) -> StyledString {
    if width == 0 {
        return StyledString::new();
    }
    let name = simple_suffix(&row.name, width);
    let shown_name = if name.length == row.name.len() {
        row.name.clone()
    } else {
        let suffix = simple_suffix(&row.name, width - 1);
        format!("…{}", &row.name[row.name.len() - suffix.length..])
    };
    let mut label = if matches!(row.node.as_ref(), Node::Section { .. }) {
        StyledString::styled(shown_name, Effect::Bold)
    } else {
        StyledString::plain(shown_name)
    };
    if name.length != row.name.len() {
        return label;
    }

    let available = width - name.width;
    let summary = if let Node::Enum(spec) = row.node.as_ref() {
        let label = enum_label(&spec.tags[spec.selected]);
        shorten_end(&format!(": {label}"), available)
    } else if let Some(value) = &row.value {
        let separator = if matches!(row.node.as_ref(), Node::OptionalScalar { .. }) {
            " ?: "
        } else {
            ": "
        };
        let value_width = available.saturating_sub(separator.len());
        if value_width == 0 {
            shorten_end(&format!("{separator}…"), available)
        } else {
            let value = match value {
                EditValue::Bool(value) => {
                    shorten_end(if *value { "true" } else { "false" }, value_width)
                }
                EditValue::String(value) => string_preview(value, value_width),
                EditValue::Number(value) => shorten_end(value, value_width),
            };
            format!("{separator}{value}")
        }
    } else {
        let marker = match row.node.as_ref() {
            Node::Section { .. } => " {}",
            Node::Array(_) => " []",
            Node::OptionalRecord {
                children: Some(_), ..
            } => " ? {}",
            Node::OptionalRecord { .. } | Node::OptionalScalar { .. } => " ?",
            Node::Option(_) | Node::Enum(_) => unreachable!("scalar row has a value"),
        };
        if has_children(&row.node) {
            shorten_end(&format!("{marker} >"), available)
        } else {
            shorten_end(marker, available)
        }
    };
    label.append_styled(summary, ColorStyle::front(PaletteColor::Secondary));
    label
}

fn selected(siv: &mut Cursive) -> Option<Arc<Row>> {
    siv.call_on_name("options", |view: &mut SelectView<Row>| view.selection())
        .flatten()
}

fn option_toggle(
    path: Vec<PathPart>,
    name: &'static str,
    checked: bool,
    replacement: impl Fn() -> Result<NickelValue, String> + Send + Sync + 'static,
) -> impl View {
    Checkbox::labelled("Set")
        .with_checked(checked)
        .on_change(move |s, _| {
            match replacement() {
                Ok(value) => {
                    if change(s, &path, Some(value)) {
                        return;
                    }
                }
                Err(error) => show_error(s, error),
            }
            s.call_on_name(name, |checkbox: &mut Checkbox| {
                checkbox.set_checked(checked)
            });
        })
        .with_name(name)
}

fn describe(siv: &mut Cursive, row: Option<&Row>) {
    let mut details = LinearLayout::vertical();
    if let Some(row) = row {
        let description = match row.node.as_ref() {
            Node::Section { description, .. }
            | Node::OptionalRecord { description, .. }
            | Node::OptionalScalar { description, .. } => description,
            Node::Option(spec) => &spec.description,
            Node::Enum(spec) => &spec.description,
            Node::Array(array) => &array.description,
        };
        let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
        details.add_child(
            Canvas::new(description)
                .with_draw(|text, printer| {
                    printer.with_color(ColorStyle::front(PaletteColor::Secondary), |printer| {
                        printer.print((0, 0), &shorten_end(text, printer.size.x));
                    });
                })
                .fixed_height(1),
        );
        let is_section = matches!(row.node.as_ref(), Node::Section { .. });
        let item_index = match row.path.last().map(|part| &part.key) {
            Some(PathKey::Index(index)) => Some(*index),
            _ => None,
        };
        if !is_section || item_index.is_some() {
            let state = siv.user_data::<Session>().unwrap();
            let origin = if lookup(&state.definitions, &row.path).is_some() {
                "User value"
            } else {
                "Default"
            };
            details.add_child(TextView::new(origin).no_wrap());
            let mut actions = LinearLayout::horizontal();
            match row.node.as_ref() {
                Node::OptionalRecord { children, .. } => {
                    let checked = children.is_some();
                    details.add_child(option_toggle(
                        row.path.clone(),
                        "value",
                        checked,
                        move || {
                            Ok(if checked {
                                NickelValue::enum_tag_posless("None")
                            } else {
                                some(NickelValue::empty_record())
                            })
                        },
                    ));
                }
                Node::OptionalScalar { state, .. } => match state {
                    OptionalScalar::Set(_) => {
                        add_value_editor(
                            &mut details,
                            row.value.clone().expect("set scalar row has a value"),
                        );
                        actions.add_child(option_toggle(row.path.clone(), "set", true, || {
                            Ok(NickelValue::enum_tag_posless("None"))
                        }));
                    }
                    OptionalScalar::Unset(initial) => {
                        details.add_child(DummyView.fixed_height(1));
                        let initial = initial.clone();
                        actions.add_child(option_toggle(
                            row.path.clone(),
                            "value",
                            false,
                            move || initial.clone().and_then(read_editor_data),
                        ));
                    }
                },
                Node::Option(_) => add_value_editor(
                    &mut details,
                    row.value.clone().expect("scalar row has a value"),
                ),
                Node::Enum(spec) => {
                    details.add_child(enum_picker(spec, row.path.clone()));
                }
                Node::Array(array) => {
                    let path = row.path.clone();
                    let index = array.children.len();
                    actions.add_child(
                        Button::new_raw("[Add]", move |s| {
                            edit_array(s, &path, ArrayEdit::Insert(index));
                        })
                        .with_name("value"),
                    );
                }
                Node::Section { .. } => (),
            }
            if let Some(index) = item_index {
                let parent = &row.path[..row.path.len() - 1];
                let path = parent.to_vec();
                let insert = Button::new_raw("[Add after]", move |s| {
                    edit_array(s, &path, ArrayEdit::Insert(index + 1));
                });
                if is_section {
                    actions.add_child(insert.with_name("value"));
                } else {
                    if !actions.is_empty() {
                        actions.add_child(DummyView.fixed_width(1));
                    }
                    actions.add_child(insert);
                }
                actions.add_child(DummyView.fixed_width(1));
                let path = parent.to_vec();
                actions.add_child(Button::new_raw("[Remove]", move |s| {
                    edit_array(s, &path, ArrayEdit::Remove(index));
                }));
            } else {
                let launch_path = matches!(row.path.as_slice(),
                    [PathPart { key: PathKey::Field(section), .. }, PathPart { key: PathKey::Field(name), .. }]
                    if section == "meta" && matches!(name.as_str(), "work_dir" | "entry_path"));
                if !launch_path
                    && !row
                        .path
                        .iter()
                        .any(|part| matches!(part.key, PathKey::Index(_)))
                {
                    if !actions.is_empty() {
                        actions.add_child(DummyView.fixed_width(1));
                    }
                    actions.add_child(Button::new_raw("[Reset]", reset));
                }
            }
            if !actions.is_empty() {
                details.add_child(actions);
            }
        }
    } else {
        details.add_child(TextView::new("No editable options."));
    }
    siv.call_on_name("details", |view: &mut LinearLayout| *view = details);
}

fn enum_picker(spec: &EnumSpec, path: Vec<PathPart>) -> impl View {
    let selected = spec.selected;
    let current = spec.tags[selected].clone();
    let mut picker = SelectView::new()
        .popup()
        .decorators("[", " v]")
        .with_all(spec.tags.iter().map(|tag| (enum_label(tag), tag.clone())))
        .on_submit(move |s, tag: &str| {
            if tag != current && !change(s, &path, Some(NickelValue::enum_tag_posless(tag))) {
                s.call_on_name("value", |picker: &mut SelectView<String>| {
                    let _ = picker.set_selection(selected);
                });
            }
        });
    let _ = picker.set_selection(selected);
    LinearLayout::horizontal().child(picker.with_name("value"))
}

fn add_value_editor(details: &mut LinearLayout, value: EditValue) {
    if let EditValue::Bool(checked) = value {
        details.add_child(
            Checkbox::new()
                .with_checked(checked)
                .on_change(|s, _| {
                    apply(s);
                })
                .with_name("value"),
        );
        return;
    }

    let text = match value {
        EditValue::String(text) | EditValue::Number(text) => text,
        EditValue::Bool(_) => unreachable!(),
    };
    details.add_child(
        EditView::new()
            .content(text)
            .on_submit(|s, _| {
                apply(s);
            })
            .with_name("value")
            .full_width(),
    );
}

fn update_status(siv: &mut Cursive) {
    let state = siv.user_data::<Session>().unwrap();
    let status = if state.definitions == state.saved {
        "Saved"
    } else {
        "Modified"
    };
    siv.call_on_name("title", |view: &mut Canvas<&'static str>| {
        *view.state_mut() = status;
    });
}

fn refresh(siv: &mut Cursive, selected_path: &[PathPart]) {
    let state = siv.user_data::<Session>().unwrap();
    state
        .expanded
        .retain(|path| option_at(&state.options, path.iter()).is_some_and(has_children));
    let mut rows = Vec::new();
    append_rows(
        &mut rows,
        &state.options,
        &[],
        &state.definitions,
        &state.expanded,
    );
    // An expanded container has no row. Select its first visible child, then
    // fall back to the closest surviving branch if the preferred path vanished.
    let index = (0..=selected_path.len()).rev().find_map(|len| {
        rows.iter().position(|row| {
            row.path
                .get(..len)
                .is_some_and(|prefix| path_keys(prefix).eq(path_keys(&selected_path[..len])))
        })
    });
    siv.call_on_name("options", |view: &mut SelectView<Row>| {
        view.clear();
        view.add_all(
            rows.into_iter()
                .map(|row| (row_label(&row, usize::MAX), row)),
        );
        if let Some(index) = index {
            let _ = view.set_selection(index);
        }
    });
    let row = selected(siv);
    describe(siv, row.as_deref());
    update_status(siv);
    let _ = siv.focus_name("options");
}

fn reveal_children(state: &mut Session, path: &[PathPart]) -> bool {
    if option_at(&state.options, path_keys(path)).is_some_and(has_children) {
        state.expanded.insert(path_keys(path).cloned().collect());
        true
    } else {
        false
    }
}

fn expand_branch(siv: &mut Cursive) {
    if let Some(row) = selected(siv)
        && reveal_children(siv.user_data::<Session>().unwrap(), &row.path)
    {
        refresh(siv, &row.path);
    }
}

fn collapse_branch(siv: &mut Cursive) {
    let Some(row) = selected(siv) else {
        return;
    };
    let Some((_, parent)) = row.path.split_last() else {
        return;
    };
    if parent.is_empty() {
        return;
    }
    // Every ancestor of a visible row is currently expanded.
    let parent_keys: Vec<_> = path_keys(parent).cloned().collect();
    let state = siv.user_data::<Session>().unwrap();
    state
        .expanded
        .retain(|path| !path.starts_with(&parent_keys));
    refresh(siv, parent);
}

fn change(siv: &mut Cursive, path: &[PathPart], value: Option<NickelValue>) -> bool {
    let state = siv.user_data::<Session>().unwrap();
    let enabling_record = value.as_ref().and_then(optional_payload).is_some()
        && matches!(
            option_at(&state.options, path_keys(path)),
            Some(Node::OptionalRecord { children: None, .. })
        );
    if !set_definition(siv, path, value) {
        return false;
    }
    let expanded = enabling_record && reveal_children(siv.user_data::<Session>().unwrap(), path);
    refresh(siv, path);
    if !expanded {
        let _ = siv.focus_name("value");
    }
    true
}

fn set_definition(siv: &mut Cursive, path: &[PathPart], value: Option<NickelValue>) -> bool {
    let state = siv.user_data::<Session>().unwrap();
    let mut candidate = state.definitions.clone();
    if let Err(error) = update_profile(&mut candidate, &state.options, path, value) {
        show_error(siv, error);
        return false;
    }
    if candidate != state.definitions {
        match state.config.evaluate(&candidate.to_string()) {
            Ok(options) => {
                state.definitions = candidate;
                state.options = options;
            }
            Err(error) => {
                show_error(siv, error);
                return false;
            }
        }
    }
    true
}

enum ArrayEdit {
    Insert(usize),
    Remove(usize),
}

fn edit_array(siv: &mut Cursive, path: &[PathPart], edit: ArrayEdit) {
    let state = siv.user_data::<Session>().unwrap();
    let Some(Node::Array(array)) = option_at(&state.options, path_keys(path)) else {
        return;
    };
    let items = lookup(&state.definitions, path)
        .cloned()
        .map_or_else(|| read_editor_data(array.value.clone()), Ok);
    let mut items = match items {
        Ok(items) => array_items(&items),
        Err(error) => {
            show_error(siv, error);
            return;
        }
    };
    let index = match edit {
        ArrayEdit::Insert(index) => {
            let item = match read_editor_data(array.element_default.clone()) {
                Ok(item) => item,
                Err(error) => {
                    show_error(siv, error);
                    return;
                }
            };
            items.insert(index, item);
            index
        }
        ArrayEdit::Remove(index) => {
            items.remove(index);
            index
        }
    };
    if !set_definition(siv, path, Some(array_value(items))) {
        return;
    }

    let state = siv.user_data::<Session>().unwrap();
    let keys: Vec<_> = path_keys(path).cloned().collect();
    // Array indexes can now refer to other elements.
    state.expanded.retain(|branch| !branch.starts_with(&keys));
    let mut selection = path.to_vec();
    if let Some(Node::Array(array)) = option_at(&state.options, keys.iter())
        && !array.children.is_empty()
    {
        selection.push(PathPart {
            key: PathKey::Index(index.min(array.children.len() - 1)),
            optional: false,
        });
        state.expanded.insert(keys);
    }
    refresh(siv, &selection);
}

fn show_error(siv: &mut Cursive, error: String) {
    let _ = siv.focus_name("value");
    siv.add_layer(
        Dialog::around(
            TextView::new(error)
                .style(ColorStyle::front(PaletteColor::TitleSecondary))
                .scrollable(),
        )
        .title("Configuration error")
        .dismiss_button("OK"),
    );
}

fn draft(siv: &mut Cursive) -> Option<(Vec<PathPart>, EditValue)> {
    let row = selected(siv)?;
    let current = row.value.as_ref()?;
    let value = if let EditValue::Bool(before) = current {
        let after = siv.call_on_name("value", |view: &mut Checkbox| view.is_checked())?;
        (*before != after).then_some(EditValue::Bool(after))
    } else {
        let after = siv.call_on_name("value", |view: &mut EditView| view.get_content())?;
        match current {
            EditValue::String(before) if before != after.as_str() => {
                Some(EditValue::String(after.to_string()))
            }
            EditValue::Number(before) if before != after.as_str() => {
                Some(EditValue::Number(after.to_string()))
            }
            _ => None,
        }
    };
    value.map(|value| (row.path.clone(), value))
}

fn parsed_draft(siv: &mut Cursive) -> Result<Option<(Vec<PathPart>, NickelValue)>, String> {
    draft(siv)
        .map(|(path, value)| {
            let value = value.into_nickel()?;
            let value = if path.last().is_some_and(|part| part.optional) {
                some(value)
            } else {
                value
            };
            Ok((path, value))
        })
        .transpose()
}

fn apply(siv: &mut Cursive) -> bool {
    match parsed_draft(siv) {
        Ok(Some((path, value))) => change(siv, &path, Some(value)),
        Err(error) => {
            show_error(siv, error);
            false
        }
        Ok(None) => true,
    }
}

fn reset(siv: &mut Cursive) {
    if let Some(row) =
        selected(siv).filter(|row| !matches!(row.node.as_ref(), Node::Section { .. }))
    {
        change(siv, &row.path, None);
    }
}

fn save(siv: &mut Cursive) {
    let draft = match parsed_draft(siv) {
        Ok(draft) => draft,
        Err(error) => {
            show_error(siv, error);
            return;
        }
    };
    let state = siv.user_data::<Session>().unwrap();
    let config = state.config.clone();
    let mut definitions = state.definitions.clone();
    let path = if let Some((path, value)) = draft {
        if let Err(error) = update_profile(&mut definitions, &state.options, &path, Some(value)) {
            show_error(siv, error);
            return;
        }
        Some(path)
    } else {
        None
    };
    let validate = definitions != state.definitions;
    let profile_changed = definitions != state.saved;
    let profile = definitions.to_string();
    let started = Instant::now();
    let worker = thread::Builder::new()
        .name("generate".into())
        .spawn(move || {
            let options = validate.then(|| config.evaluate(&profile)).transpose()?;
            let outputs = config.save_and_generate(&profile, profile_changed);
            Ok(SaveResult {
                profile,
                edit: path.map(|path| (path, options)),
                outputs,
            })
        });
    match worker {
        Ok(worker) => {
            *state.generation.lock().unwrap() = Some(Generation { started, worker });
            siv.set_fps(10);
        }
        Err(error) => siv.add_layer(Dialog::info(format!("Could not start generation: {error}"))),
    }
}

fn finish_generation(siv: &mut Cursive) {
    let state = siv.user_data::<Session>().unwrap();
    let generation = {
        let mut generation = state.generation.lock().unwrap();
        if !generation
            .as_ref()
            .is_some_and(|job| job.worker.is_finished())
        {
            return;
        }
        generation.take().unwrap()
    };
    siv.set_fps(0);
    let result = match generation.worker.join() {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            show_error(siv, error);
            return;
        }
        Err(_) => {
            siv.add_layer(Dialog::info(
                "Configuration generation failed unexpectedly.",
            ));
            return;
        }
    };
    let state = siv.user_data::<Session>().unwrap();
    match result.outputs {
        Ok(written) => {
            state.written = written;
            siv.quit();
        }
        Err(error) => {
            if let Some((path, options)) = result.edit {
                if let Some(options) = options {
                    match read_editor_data(result.profile) {
                        Ok(definitions) => state.definitions = definitions,
                        Err(error) => {
                            show_error(siv, error);
                            return;
                        }
                    }
                    state.options = options;
                }
                refresh(siv, &path);
                let _ = siv.focus_name("value");
            }
            siv.add_layer(Dialog::info(format!("Could not generate: {error}")));
        }
    }
}

fn quit(siv: &mut Cursive) {
    let state = siv.user_data::<Session>().unwrap();
    if state.definitions != state.saved || draft(siv).is_some() {
        siv.add_layer(
            Dialog::text("Discard unsaved changes?")
                .button("Keep editing", |s| {
                    s.pop_layer();
                })
                .button("Discard", Cursive::quit),
        );
    } else {
        siv.quit();
    }
}

pub(crate) fn run(config: Config, title: &str) -> Result<Vec<PathBuf>, String> {
    let definitions = config.load()?;
    let options = config.evaluate(&definitions.to_string())?;
    let mut siv = CursiveRunnable::new(terminal::init);
    let generation = Arc::new(Mutex::new(None::<Generation>));
    siv.set_user_data(Session {
        config,
        saved: definitions.clone(),
        definitions,
        options,
        expanded: HashSet::new(),
        written: Vec::new(),
        generation: Arc::clone(&generation),
    });
    let mut theme = siv.current_theme().clone();
    theme.shadow = false;
    theme.borders = BorderStyle::None;
    theme.palette[PaletteColor::Background] = Color::Rgb(18, 24, 32);
    theme.palette[PaletteColor::View] = Color::Rgb(24, 33, 43);
    theme.palette[PaletteColor::Primary] = Color::Rgb(219, 228, 237);
    theme.palette[PaletteColor::Secondary] = Color::Rgb(159, 178, 193);
    theme.palette[PaletteColor::TitlePrimary] = Color::Rgb(133, 205, 213);
    theme.palette[PaletteColor::TitleSecondary] = Color::Rgb(255, 156, 149);
    theme.palette[PaletteColor::Highlight] = Color::Rgb(53, 100, 112);
    theme.palette[PaletteColor::HighlightInactive] = Color::Rgb(45, 61, 73);
    siv.set_theme(theme);

    let options = SelectView::<Row>::new()
        .on_select(|s, row| {
            describe(s, Some(row));
        })
        .on_submit(|s, _: &Row| {
            let _ = s.focus_name("value");
        })
        .with_name("options");
    let options = OnLayoutView::new(options, |view, size| {
        for (label, row) in view.get_mut().iter_mut() {
            *label = row_label(row, size.x);
        }
        view.layout(size);
    })
    .scrollable();
    // Keep unhandled navigation keys from moving focus to the other pane.
    let pane_navigation = |event: &Event| {
        matches!(
            event,
            Event::Key(Key::Up | Key::Down | Key::Tab) | Event::Shift(Key::Tab)
        )
    };
    let options = OnEventView::new(options)
        .on_pre_event(Key::Left, collapse_branch)
        .on_pre_event(Key::Right, expand_branch)
        .on_event(EventTrigger::from_fn(pane_navigation), |_| {})
        .full_screen();
    let separator = Canvas::new(())
        .with_draw(|_, printer| {
            printer.with_color(ColorStyle::front(PaletteColor::Secondary), |printer| {
                printer.print_hline((0, 0), printer.size.x, "─");
            });
        })
        .fixed_height(1);
    let details = PaddedView::lrtb(0, 0, 1, 1, LinearLayout::vertical().with_name("details"))
        .full_width()
        .fixed_height(6);
    let details =
        OnEventView::new(details).on_event(EventTrigger::from_fn(pane_navigation), |_| {});
    let entry = title.to_owned();
    let title_generation = Arc::clone(&generation);
    let spinner = ProgressStyle::default_spinner();
    let title = Canvas::new("Saved")
        .with_draw(move |status, printer| {
            let text = match title_generation.lock().unwrap().as_ref() {
                Some(job) => {
                    let elapsed = job.started.elapsed();
                    let frame = spinner.get_tick_str((elapsed.as_millis() / 100) as u64);
                    format!("{entry} — {frame} {GENERATING}  {} s", elapsed.as_secs())
                }
                None => format!("{entry} — {status}"),
            };
            let width = printer.size.x;
            let text = if simple_suffix(&text, width).length == text.len() {
                text
            } else {
                let suffix = simple_suffix(&text, width.saturating_sub(1));
                format!("…{}", &text[text.len() - suffix.length..])
            };
            let line = StyledString::styled(text, Effect::Bold);
            let column = HAlign::Center.get_offset(line.width(), width);
            printer.print_styled((column, 0), &line);
        })
        .with_name("title");
    // Non-breaking spaces keep each shortcut together when the footer wraps.
    let footer = TextView::new(
        [
            "[←/→] Collapse / Expand",
            "[Enter] Edit / Confirm",
            "[Esc] Back to tree",
            "[F2] Save & generate",
            "[F10] Quit",
        ]
        .map(|hint| hint.replace(' ', "\u{a0}"))
        .join("    "),
    );
    let margins = Margins::lrtb(2, 2, 0, 0);
    siv.add_fullscreen_layer(
        LinearLayout::vertical()
            .child(PaddedView::new(margins, title))
            .child(DummyView.fixed_height(1))
            .child(PaddedView::new(margins, options))
            .child(PaddedView::new(margins, separator))
            .child(details)
            .child(PaddedView::new(margins, footer)),
    );
    siv.clear_global_callbacks(Event::CtrlChar('c'));
    siv.set_on_pre_event_inner(EventTrigger::any(), move |event| match event {
        Event::Refresh | Event::WindowResize | Event::Exit => None,
        _ if generation.lock().unwrap().is_some() => Some(EventResult::with_cb(finish_generation)),
        Event::CtrlChar('c') => Some(EventResult::with_cb(Cursive::quit)),
        _ => None,
    });
    siv.set_on_pre_event(Event::Refresh, finish_generation);
    siv.add_global_callback(Key::F2, save);
    siv.add_global_callback(Key::F10, quit);
    siv.add_global_callback(Key::Esc, |s| {
        if s.screen().len() > 1 {
            s.pop_layer();
        } else {
            let row = selected(s);
            describe(s, row.as_deref());
            let _ = s.focus_name("options");
        }
    });
    refresh(&mut siv, &[]);
    siv.try_run().map_err(|error| error.to_string())?;
    Ok(siv.take_user_data::<Session>().unwrap().written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ArraySpec, OptionSpec};

    #[test]
    fn expanded_rows_replace_their_containers() {
        let array = |children| {
            Arc::new(Node::Array(ArraySpec {
                description: String::new(),
                children,
                value: String::new(),
                element_default: String::new(),
            }))
        };
        let goal = Arc::new(Node::Option(OptionSpec {
            description: String::new(),
            value: EditValue::String("gzip_src".into()),
        }));
        let build = Arc::new(Node::Section {
            description: String::new(),
            children: Options::from([("goals".into(), array(vec![goal]))]),
        });
        let options = Options::from([("build".into(), build), ("empty".into(), array(vec![]))]);
        let labels = |expanded: &HashSet<Vec<PathKey>>| {
            let mut rows = Vec::new();
            append_rows(
                &mut rows,
                &options,
                &[],
                &NickelValue::empty_record(),
                expanded,
            );
            rows.iter()
                .map(|row| row_label(row, 80).source().to_owned())
                .collect::<Vec<_>>()
        };
        let build = PathKey::Field("build".into());
        let goals = PathKey::Field("goals".into());
        let mut expanded = HashSet::new();

        assert_eq!(labels(&expanded), ["build {} >", "empty []"]);
        expanded.insert(vec![build.clone()]);
        assert_eq!(labels(&expanded), ["build.goals [] >", "empty []"]);
        expanded.insert(vec![build, goals]);
        assert_eq!(
            labels(&expanded),
            [r#"build.goals.0: "gzip_src""#, "empty []"]
        );
    }

    #[test]
    fn row_summary_preserves_the_path_and_marks_shortened_values() {
        let value = EditValue::String("ab\"界def".into());
        let row = Row {
            path: Vec::new(),
            node: Arc::new(Node::Option(OptionSpec {
                description: String::new(),
                value: value.clone(),
            })),
            name: "build.goals.0".into(),
            value: Some(value),
        };

        assert_eq!(
            row_label(&row, 40).source(),
            r#"build.goals.0: "ab\"界def""#
        );
        assert_eq!(row_label(&row, 21).source(), "build.goals.0: \"ab\"…");
        assert_eq!(row_label(&row, 8).source(), "…goals.0");
    }

    #[test]
    fn editing_and_resetting_a_child_preserves_the_optional_record() {
        let mut definitions = NickelValue::empty_record();
        let path = [
            PathPart {
                key: PathKey::Field("proxy".into()),
                optional: true,
            },
            PathPart {
                key: PathKey::Field("port".into()),
                optional: false,
            },
        ];

        let port = NickelValue::number_posless(3128);
        update(&mut definitions, &path, Some(port.clone()));
        assert_eq!(lookup(&definitions, &path), Some(&port));
        update(&mut definitions, &path, None);
        assert_eq!(lookup(&definitions, &path), None);
        assert_eq!(
            lookup(&definitions, &path[..1]),
            Some(&some(NickelValue::empty_record()))
        );
        update(&mut definitions, &path[..1], None);
        assert_eq!(definitions, NickelValue::empty_record());
    }

    #[test]
    fn editing_an_inherited_array_item_preserves_siblings() {
        let children = ["first", "second"].map(|value| {
            Arc::new(Node::Option(OptionSpec {
                description: String::new(),
                value: EditValue::String(value.into()),
            }))
        });
        let values = Arc::new(Node::Array(ArraySpec {
            description: String::new(),
            children: children.into(),
            value: r#"["first", "second"]"#.into(),
            element_default: r#""""#.into(),
        }));
        let options = Options::from([("names".to_owned(), values)]);
        let mut profile = NickelValue::empty_record();
        let path = [
            PathPart {
                key: PathKey::Field("names".into()),
                optional: false,
            },
            PathPart {
                key: PathKey::Index(1),
                optional: false,
            },
        ];
        update_profile(
            &mut profile,
            &options,
            &path,
            Some(NickelValue::string_posless("changed")),
        )
        .unwrap();
        assert_eq!(
            profile,
            read_editor_data(r#"{ names = ["first", "changed"] }"#.into()).unwrap(),
        );
    }
}
