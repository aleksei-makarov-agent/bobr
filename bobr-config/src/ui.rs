mod terminal;

use crate::GENERATING;
use crate::config::{
    ArrayElement, Config, EditValue, EnumChoice, EnumSpec, Node, Options, read_editor_data,
    record_field, set_record_field,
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
    path: Vec<PathKey>,
    node: Arc<Node>,
    name: String,
    value: Option<EditValue>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum PathKey {
    Field(String),
    Index(usize),
    Payload,
    NestedEnum,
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
    values_source: String,
    edit: Option<(Vec<PathKey>, Option<Options>)>,
    outputs: Result<Vec<PathBuf>, String>,
}

fn child_value<'a>(value: &'a NickelValue, key: &PathKey) -> Option<&'a NickelValue> {
    match key {
        PathKey::Field(name) => record_field(value, name),
        PathKey::Index(index) => value.as_array()?.into_opt()?.array.get(*index),
        PathKey::Payload | PathKey::NestedEnum => value.as_enum_variant()?.arg.as_ref(),
    }
}

fn lookup<'a>(value: &'a NickelValue, path: &[PathKey]) -> Option<&'a NickelValue> {
    path.iter().try_fold(value, child_value)
}

fn update(value: &mut NickelValue, path: &[PathKey], definition: Option<NickelValue>) {
    let (key, rest) = path.split_first().expect("option path is nonempty");
    let replacement = if rest.is_empty() {
        definition
    } else {
        let existing = child_value(value, key);
        if existing.is_none() && definition.is_none() {
            return;
        }
        let mut child = existing.cloned().unwrap_or_else(NickelValue::empty_record);
        update(&mut child, rest, definition);
        if matches!(key, PathKey::Field(_))
            && child.as_record().is_some_and(|fields| fields.is_empty())
        {
            None
        } else {
            Some(child)
        }
    };
    match key {
        PathKey::Field(name) => set_record_field(value, name, replacement),
        PathKey::Index(index) => {
            let mut items = array_items(value);
            items[*index] = replacement.expect("array items are edited or removed from the array");
            *value = array_value(items);
        }
        PathKey::Payload | PathKey::NestedEnum => {
            let tag = value
                .as_enum_variant()
                .expect("expected an enum variant")
                .tag;
            *value = NickelValue::enum_variant_posless(tag, replacement);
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

fn option_at<'a>(options: &'a Options, path: &[PathKey]) -> Option<&'a Node> {
    let (PathKey::Field(name), rest) = path.split_first()? else {
        return None;
    };
    rest.iter()
        .try_fold(options.get(name)?.as_ref(), |node, key| match (node, key) {
            (Node::Section { children, .. }, PathKey::Field(name)) => {
                children.get(name).map(Arc::as_ref)
            }
            (Node::Array(array), PathKey::Index(index)) => {
                array.children.get(*index).map(Arc::as_ref)
            }
            (Node::Enum(spec), PathKey::Payload | PathKey::NestedEnum) => spec.payload.as_deref(),
            _ => None,
        })
}

fn update_definitions(
    definitions: &mut NickelValue,
    options: &Options,
    path: &[PathKey],
    value: Option<NickelValue>,
) -> Result<(), String> {
    for (depth, key) in path.iter().enumerate() {
        let parent_path = &path[..depth];
        let saved = lookup(definitions, parent_path);
        let seed = match key {
            PathKey::Index(_) if saved.and_then(|array| child_value(array, key)).is_none() => {
                option_at(options, parent_path)
            }
            PathKey::Payload | PathKey::NestedEnum => {
                let Some(node @ Node::Enum(spec)) = option_at(options, parent_path) else {
                    unreachable!("a payload must have an enumeration parent");
                };
                let usable = saved
                    .and_then(NickelValue::as_enum_variant)
                    .is_some_and(|variant| {
                        let Some(arg) = &variant.arg else {
                            return false;
                        };
                        let same_shape = match path.get(depth + 1) {
                            Some(PathKey::Field(_)) => arg.as_record().is_some(),
                            Some(PathKey::Index(_)) => arg.as_array().is_some(),
                            Some(PathKey::Payload | PathKey::NestedEnum) => {
                                arg.as_enum_variant().is_some()
                            }
                            None => true,
                        };
                        variant.tag.label() == spec.tag() && same_shape
                    });
                (!usable).then_some(node)
            }
            _ => None,
        };
        if let Some(node) = seed {
            update(
                definitions,
                parent_path,
                Some(read_editor_data(node.nickel_source())?),
            );
        }
    }
    update(definitions, path, value);
    Ok(())
}

fn has_children(node: &Node) -> bool {
    match node {
        Node::Section { children, .. } => !children.is_empty(),
        Node::Array(array) => !array.children.is_empty(),
        Node::Enum(spec) => spec
            .payload
            .as_deref()
            .is_some_and(|payload| match payload {
                Node::Enum(_) => true,
                _ => has_children(payload),
            }),
        Node::Scalar(_) => false,
    }
}

fn append_rows(
    rows: &mut Vec<Row>,
    options: &Options,
    path: &[PathKey],
    definitions: &NickelValue,
    expanded: &HashSet<Vec<PathKey>>,
) {
    for (name, node) in options {
        let mut child = path.to_vec();
        child.push(PathKey::Field(name.clone()));
        append_row(rows, child, node, definitions, expanded);
    }
}

fn append_children(
    rows: &mut Vec<Row>,
    path: &[PathKey],
    node: &Node,
    definitions: &NickelValue,
    expanded: &HashSet<Vec<PathKey>>,
) {
    match node {
        Node::Section { children, .. } => append_rows(rows, children, path, definitions, expanded),
        Node::Array(array) => {
            for (index, item) in array.children.iter().enumerate() {
                let mut child = path.to_vec();
                child.push(PathKey::Index(index));
                append_row(rows, child, item, definitions, expanded);
            }
        }
        Node::Enum(spec) => {
            if let Some(payload) = &spec.payload {
                let mut child = path.to_vec();
                if matches!(payload.as_ref(), Node::Enum(_)) {
                    child.push(PathKey::NestedEnum);
                    append_row(rows, child, payload, definitions, expanded);
                } else {
                    child.push(PathKey::Payload);
                    append_children(rows, &child, payload, definitions, expanded);
                }
            }
        }
        Node::Scalar(_) => (),
    }
}

fn append_row(
    rows: &mut Vec<Row>,
    path: Vec<PathKey>,
    node: &Arc<Node>,
    definitions: &NickelValue,
    expanded: &HashSet<Vec<PathKey>>,
) {
    if has_children(node) && expanded.contains(&path) {
        append_children(rows, &path, node, definitions, expanded);
        return;
    }
    let name = path_name(&path);
    let scalar = match node.as_ref() {
        Node::Scalar(spec) => Some((&spec.value, lookup(definitions, &path))),
        Node::Enum(spec) => match spec.payload.as_deref() {
            Some(Node::Scalar(scalar)) => {
                let saved = lookup(definitions, &path)
                    .and_then(NickelValue::as_enum_variant)
                    .filter(|variant| variant.tag.label() == spec.tag())
                    .and_then(|variant| variant.arg.as_ref());
                Some((&scalar.value, saved))
            }
            _ => None,
        },
        _ => None,
    };
    let value = scalar.map(|(current, saved)| {
        saved
            .and_then(EditValue::from_nickel)
            .unwrap_or_else(|| current.clone())
    });
    rows.push(Row {
        path,
        node: Arc::clone(node),
        name,
        value,
    });
}

fn path_name(path: &[PathKey]) -> String {
    path.iter()
        .filter_map(|key| match key {
            PathKey::Field(name) if name.chars().any(char::is_control) => Some(format!("{name:?}")),
            PathKey::Field(name) => Some(ident_quoted(name.as_str())),
            PathKey::Index(index) => Some(index.to_string()),
            PathKey::NestedEnum => Some("value".to_owned()),
            PathKey::Payload => None,
        })
        .collect::<Vec<_>>()
        .join(".")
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
    let mut prefix = match row.node.as_ref() {
        Node::Enum(spec) => format!(": {}", enum_label(spec.tag())),
        Node::Section { .. } => " {}".to_owned(),
        Node::Array(_) => " []".to_owned(),
        Node::Scalar(_) => ":".to_owned(),
    };
    if let Some(value) = &row.value {
        prefix.push(' ');
        let value_width = available.saturating_sub(simple_prefix(&prefix, usize::MAX).width);
        let value = match value {
            EditValue::Bool(value) => {
                shorten_end(if *value { "true" } else { "false" }, value_width)
            }
            EditValue::String(value) => string_preview(value, value_width),
            EditValue::Number(value) => shorten_end(value, value_width),
        };
        if value_width == 0 {
            prefix.push('…');
        } else {
            prefix.push_str(&value);
        }
    } else {
        if let Node::Enum(spec) = row.node.as_ref() {
            match spec.payload.as_deref() {
                Some(Node::Section { .. }) => prefix.push_str(" {}"),
                Some(Node::Array(_)) => prefix.push_str(" []"),
                Some(Node::Enum(nested)) => {
                    prefix.push(' ');
                    prefix.push_str(&enum_label(nested.tag()));
                }
                _ => (),
            }
        }
        if has_children(&row.node) {
            prefix.push_str(" >");
        }
    }
    let summary = shorten_end(&prefix, available);
    label.append_styled(summary, ColorStyle::front(PaletteColor::Secondary));
    label
}

fn selected(siv: &mut Cursive) -> Option<Arc<Row>> {
    siv.call_on_name("options", |view: &mut SelectView<Row>| view.selection())
        .flatten()
}

fn focus_editor(siv: &mut Cursive) {
    if siv.focus_name("variant").is_err() {
        let _ = siv.focus_name("value");
    }
}

fn resettable(path: &[PathKey]) -> bool {
    let launch_path = matches!(path, [PathKey::Field(section), PathKey::Field(name)]
        if section == "meta" && matches!(name.as_str(), "work_dir" | "entry_path"));
    !launch_path && path.iter().all(|part| matches!(part, PathKey::Field(_)))
}

fn describe(siv: &mut Cursive, row: Option<&Row>) {
    let mut details = LinearLayout::vertical();
    if let Some(row) = row {
        let description = match row.node.as_ref() {
            Node::Section { description, .. } => description,
            Node::Scalar(spec) => &spec.description,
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
        let item_index = match row.path.last() {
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
            let mut array = None;
            match row.node.as_ref() {
                Node::Scalar(_) => add_value_editor(
                    &mut details,
                    row.value.clone().expect("scalar row has a value"),
                ),
                Node::Enum(spec) => {
                    let mut controls =
                        LinearLayout::horizontal().child(enum_picker(spec, row.path.clone()));
                    if let Some(value) = &row.value {
                        controls.add_child(DummyView.fixed_width(1));
                        add_value_editor(&mut controls, value.clone());
                    }
                    details.add_child(controls);
                    if let Some(Node::Array(payload)) = spec.payload.as_deref() {
                        let mut path = row.path.clone();
                        path.push(PathKey::Payload);
                        array = Some((path, payload.children.len()));
                    }
                }
                Node::Array(spec) => array = Some((row.path.clone(), spec.children.len())),
                Node::Section { .. } => (),
            }
            if let Some((path, index)) = array {
                actions.add_child(
                    Button::new_raw("[Add]", move |s| {
                        add_array_item(s, &path, index);
                    })
                    .with_name("value"),
                );
            }
            if let Some(index) = item_index {
                let parent = &row.path[..row.path.len() - 1];
                let path = parent.to_vec();
                let insert = Button::new_raw("[Add after]", move |s| {
                    add_array_item(s, &path, index + 1);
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
            } else if resettable(&row.path) {
                if !actions.is_empty() {
                    actions.add_child(DummyView.fixed_width(1));
                }
                actions.add_child(Button::new_raw("[Reset]", reset));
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

fn enum_choices(choices: &[EnumChoice]) -> SelectView<usize> {
    SelectView::new().with_all(
        choices
            .iter()
            .enumerate()
            .map(|(index, choice)| (enum_label(&choice.tag), index)),
    )
}

fn enum_picker(spec: &EnumSpec, path: Vec<PathKey>) -> impl View {
    let selected = spec.selected;
    let choices = spec.choices.clone();
    let mut picker = enum_choices(&choices)
        .popup()
        .decorators("[", " v]")
        .on_submit(move |s, index: &usize| {
            if *index == selected {
                return;
            }
            let choice = &choices[*index];
            let accepted = match choice.initial.clone().and_then(read_editor_data) {
                Ok(value) => change(s, &path, Some(value)),
                Err(error) => {
                    show_error(
                        s,
                        format!(
                            "Cannot select {} for `{}`.\n\n{error}",
                            enum_label(&choice.tag),
                            path_name(&path),
                        ),
                    );
                    false
                }
            };
            if accepted {
                let _ = s.focus_name("variant");
            } else {
                s.call_on_name("variant", |picker: &mut SelectView<usize>| {
                    let _ = picker.set_selection(selected);
                });
            }
        });
    let _ = picker.set_selection(selected);
    picker.with_name("variant")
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

fn refresh(siv: &mut Cursive, selected_path: &[PathKey]) {
    let state = siv.user_data::<Session>().unwrap();
    state
        .expanded
        .retain(|path| option_at(&state.options, path).is_some_and(has_children));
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
                .is_some_and(|prefix| prefix == &selected_path[..len])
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

fn reveal_children(state: &mut Session, path: &[PathKey]) -> bool {
    if option_at(&state.options, path).is_some_and(has_children) {
        state.expanded.insert(path.to_vec());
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
    let parent = parent.strip_suffix(&[PathKey::Payload]).unwrap_or(parent);
    let state = siv.user_data::<Session>().unwrap();
    state.expanded.retain(|path| !path.starts_with(parent));
    refresh(siv, parent);
}

fn change(siv: &mut Cursive, path: &[PathKey], value: Option<NickelValue>) -> bool {
    let state = siv.user_data::<Session>().unwrap();
    let tag = value
        .as_ref()
        .and_then(NickelValue::as_enum_variant)
        .map(|value| value.tag);
    let changes_variant = match option_at(&state.options, path) {
        Some(Node::Enum(spec)) => tag.is_none_or(|tag| tag.label() != spec.tag()),
        _ => false,
    };
    if let Err(error) = set_definition(state, path, value) {
        let error = if let Some(tag) = tag.filter(|_| changes_variant) {
            format!(
                "Cannot select {} for `{}`.\n\n{error}",
                enum_label(tag.label()),
                path_name(path)
            )
        } else {
            error
        };
        show_error(siv, error);
        return false;
    }
    if changes_variant {
        state.expanded.retain(|branch| !branch.starts_with(path));
    }
    refresh(siv, path);
    focus_editor(siv);
    true
}

fn set_definition(
    state: &mut Session,
    path: &[PathKey],
    value: Option<NickelValue>,
) -> Result<(), String> {
    let mut candidate = state.definitions.clone();
    update_definitions(&mut candidate, &state.options, path, value)?;
    if candidate != state.definitions {
        state.options = state.config.evaluate(&candidate.to_string())?;
        state.definitions = candidate;
    }
    Ok(())
}

enum ArrayEdit {
    Insert { index: usize, item: NickelValue },
    Remove(usize),
}

fn add_array_item(siv: &mut Cursive, path: &[PathKey], index: usize) {
    let state = siv.user_data::<Session>().unwrap();
    let Some(Node::Array(array)) = option_at(&state.options, path) else {
        return;
    };
    match &array.element {
        ArrayElement::Value(source) => {
            let value = read_editor_data(source.clone());
            insert_array_item(siv, path, index, value);
        }
        ArrayElement::Enum(choices) => {
            let choices = choices.clone();
            let path = path.to_vec();
            let picker = enum_choices(&choices).on_submit(move |s, selected: &usize| {
                let choice = &choices[*selected];
                let value = choice
                    .initial
                    .clone()
                    .and_then(read_editor_data)
                    .map_err(|error| {
                        format!(
                            "Cannot add {} to `{}`.\n\n{error}",
                            enum_label(&choice.tag),
                            path_name(&path),
                        )
                    });
                s.pop_layer();
                insert_array_item(s, &path, index, value);
            });
            siv.add_layer(
                Dialog::around(picker.scrollable())
                    .title("Select variant")
                    .dismiss_button("Cancel"),
            );
        }
    }
}

fn insert_array_item(
    siv: &mut Cursive,
    path: &[PathKey],
    index: usize,
    value: Result<NickelValue, String>,
) {
    match value {
        Ok(item) => edit_array(siv, path, ArrayEdit::Insert { index, item }),
        Err(error) => show_error(siv, error),
    }
}

fn edit_array(siv: &mut Cursive, path: &[PathKey], edit: ArrayEdit) {
    let state = siv.user_data::<Session>().unwrap();
    let Some(node @ Node::Array(array)) = option_at(&state.options, path) else {
        return;
    };
    let items = lookup(&state.definitions, path)
        .filter(|value| {
            value.as_array().is_some_and(|items| {
                items.into_opt().map_or(0, |items| items.array.len()) == array.children.len()
            })
        })
        .cloned()
        .map_or_else(|| read_editor_data(node.nickel_source()), Ok);
    let mut items = match items {
        Ok(items) => array_items(&items),
        Err(error) => {
            show_error(siv, error);
            return;
        }
    };
    let (index, tag) = match edit {
        ArrayEdit::Insert { index, item } => {
            let tag = item.as_enum_variant().map(|value| value.tag);
            items.insert(index, item);
            (index, tag)
        }
        ArrayEdit::Remove(index) => {
            items.remove(index);
            (index, None)
        }
    };
    if let Err(error) = set_definition(state, path, Some(array_value(items))) {
        let error = if let Some(tag) = tag {
            format!(
                "Cannot add {} to `{}`.\n\n{error}",
                enum_label(tag.label()),
                path_name(path)
            )
        } else {
            error
        };
        show_error(siv, error);
        return;
    }

    let visible_path = path.strip_suffix(&[PathKey::Payload]).unwrap_or(path);
    // Array indexes can now refer to other elements.
    state
        .expanded
        .retain(|branch| !branch.starts_with(visible_path));
    let mut selection = path.to_vec();
    if let Some(Node::Array(array)) = option_at(&state.options, path)
        && !array.children.is_empty()
    {
        selection.push(PathKey::Index(index.min(array.children.len() - 1)));
        state.expanded.insert(visible_path.to_vec());
    }
    refresh(siv, &selection);
}

fn show_error(siv: &mut Cursive, error: String) {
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

fn draft(siv: &mut Cursive) -> Option<(Vec<PathKey>, EditValue)> {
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
    value.map(|value| {
        let mut path = row.path.clone();
        if matches!(row.node.as_ref(), Node::Enum(_)) {
            path.push(PathKey::Payload);
        }
        (path, value)
    })
}

fn parsed_draft(siv: &mut Cursive) -> Result<Option<(Vec<PathKey>, NickelValue)>, String> {
    draft(siv)
        .map(|(path, value)| Ok((path, value.into_nickel()?)))
        .transpose()
}

fn apply(siv: &mut Cursive) -> bool {
    match parsed_draft(siv) {
        Ok(Some((path, value))) => {
            if change(siv, &path, Some(value)) {
                let _ = siv.focus_name("value");
                true
            } else {
                false
            }
        }
        Err(error) => {
            show_error(siv, error);
            false
        }
        Ok(None) => true,
    }
}

fn reset(siv: &mut Cursive) {
    if let Some(row) = selected(siv)
        .filter(|row| resettable(&row.path) && !matches!(row.node.as_ref(), Node::Section { .. }))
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
        if let Err(error) = update_definitions(&mut definitions, &state.options, &path, Some(value))
        {
            show_error(siv, error);
            return;
        }
        Some(path)
    } else {
        None
    };
    let validate = definitions != state.definitions;
    let values_changed = definitions != state.saved;
    let values_source = definitions.to_string();
    let started = Instant::now();
    let worker = thread::Builder::new()
        .name("generate".into())
        .spawn(move || {
            let options = validate
                .then(|| config.evaluate(&values_source))
                .transpose()?;
            let outputs = config.save_and_generate(&values_source, values_changed);
            Ok(SaveResult {
                values_source,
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
                    match read_editor_data(result.values_source) {
                        Ok(definitions) => state.definitions = definitions,
                        Err(error) => {
                            show_error(siv, error);
                            return;
                        }
                    }
                    state.options = options;
                }
                refresh(siv, &path);
                focus_editor(siv);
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
        .on_submit(|s, _: &Row| focus_editor(s))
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
    use crate::config::{ArraySpec, ScalarSpec};

    #[test]
    fn expanded_rows_replace_their_containers() {
        let array = |children| {
            Arc::new(Node::Array(ArraySpec {
                description: String::new(),
                children,
                element: ArrayElement::Value(String::new()),
            }))
        };
        let goal = Arc::new(Node::Scalar(ScalarSpec {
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
            node: Arc::new(Node::Scalar(ScalarSpec {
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
    fn editing_inherited_enum_fields_preserves_siblings_and_reset_restores_the_enum() {
        let directory = tempfile::tempdir().unwrap();
        let entry = directory.path().join("project.ncl");
        std::fs::write(
            &entry,
            r#"
            fun definitions => {
              progress
                | [| 'Auto, 'Fixed {
                  rows | Number | default = 5,
                  label | String | default = "",
                  generated | String | not_exported | default = "internal",
                } |]
                | default = 'Fixed { rows = 12 },
            } & definitions
        "#,
        )
        .unwrap();
        let config = Config::new(&entry, None).unwrap();
        assert!(config.generate_saved().unwrap().is_empty());
        let mut definitions = config.load().unwrap();
        let baseline = definitions.clone();
        let options = config.evaluate(&definitions.to_string()).unwrap();
        let path = [
            PathKey::Field("progress".into()),
            PathKey::Payload,
            PathKey::Field("label".into()),
        ];
        let label = NickelValue::string_posless("jobs");
        assert!(!resettable(&path));
        assert!(resettable(&path[..1]));
        update_definitions(&mut definitions, &options, &path, Some(label.clone())).unwrap();
        assert_eq!(lookup(&definitions, &path), Some(&label));
        let expected = read_editor_data(r#"'Fixed { rows = 12, label = "jobs" }"#.into()).unwrap();
        assert_eq!(lookup(&definitions, &path[..1]), Some(&expected));

        config
            .save_and_generate(&definitions.to_string(), true)
            .unwrap();
        let mut definitions = config.load().unwrap();
        let options = config.evaluate(&definitions.to_string()).unwrap();
        update_definitions(&mut definitions, &options, &path[..1], None).unwrap();
        assert_eq!(definitions, baseline);
        let options = config.evaluate(&definitions.to_string()).unwrap();
        assert!(
            matches!(option_at(&options, &path), Some(Node::Scalar(spec))
            if spec.value == EditValue::String(String::new()))
        );
    }

    #[test]
    fn editing_an_inherited_array_item_preserves_siblings() {
        let children = ["first", "second"].map(|value| {
            Arc::new(Node::Scalar(ScalarSpec {
                description: String::new(),
                value: EditValue::String(value.into()),
            }))
        });
        let values = Arc::new(Node::Array(ArraySpec {
            description: String::new(),
            children: children.into(),
            element: ArrayElement::Value(r#""""#.into()),
        }));
        let options = Options::from([("names".to_owned(), values)]);
        let mut definitions = NickelValue::empty_record();
        let path = [PathKey::Field("names".into()), PathKey::Index(1)];
        update_definitions(
            &mut definitions,
            &options,
            &path,
            Some(NickelValue::string_posless("changed")),
        )
        .unwrap();
        assert_eq!(
            definitions,
            read_editor_data(r#"{ names = ["first", "changed"] }"#.into()).unwrap(),
        );
    }
}
