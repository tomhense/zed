mod indentation_indicator;

use std::{num::NonZeroU32, sync::Arc};

use editor::Editor;
use fuzzy::{StringMatch, StringMatchCandidate, match_strings};
use gpui::{DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, WeakEntity, actions};
pub use indentation_indicator::IndentationIndicator;
use language::{Buffer, IndentationOverride, language_settings::LanguageSettings};
use picker::{Picker, PickerDelegate};
use ui::{HighlightedLabel, ListItem, ListItemSpacing, prelude::*};
use workspace::ModalView;

actions!(
    indentation_selector,
    [
        /// Selects the indentation of the current file.
        Toggle
    ]
);

const MAX_TAB_SIZE: u32 = 8;

pub fn init(cx: &mut App) {
    cx.observe_new(IndentationSelector::register).detach();
}

/// Describes how a buffer is indented, e.g. "Spaces: 4" or "Tab Size: 4".
pub fn indentation_label(hard_tabs: bool, tab_size: NonZeroU32) -> SharedString {
    if hard_tabs {
        format!("Tab Size: {tab_size}").into()
    } else {
        format!("Spaces: {tab_size}").into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IndentationChoice {
    Indent(IndentationOverride),
    DetectFromContent,
}

impl IndentationChoice {
    fn label(&self) -> SharedString {
        match self {
            Self::Indent(indentation) => {
                indentation_label(indentation.hard_tabs, indentation.tab_size)
            }
            Self::DetectFromContent => "Detect Indentation from Content".into(),
        }
    }

    fn apply(&self, buffer: &mut Buffer, cx: &mut Context<Buffer>) {
        match self {
            Self::Indent(indentation) => buffer.set_indentation_override(Some(*indentation), cx),
            Self::DetectFromContent => {
                buffer.set_indentation_override(None, cx);
                buffer.detect_indentation(cx);
                let settings = LanguageSettings::for_buffer(buffer, cx);
                // Detection is explicitly requested here, so apply it even
                // when it is disabled in the settings.
                if !settings.detect_indentation
                    && let Some(detected) = buffer.detected_indentation().copied()
                {
                    let hard_tabs = detected.hard_tabs.unwrap_or(settings.hard_tabs);
                    let tab_size = detected
                        .tab_size
                        .filter(|_| !hard_tabs)
                        .unwrap_or(settings.tab_size);
                    buffer.set_indentation_override(
                        Some(IndentationOverride {
                            hard_tabs,
                            tab_size,
                        }),
                        cx,
                    );
                }
            }
        }
    }
}

pub struct IndentationSelector {
    picker: Entity<Picker<IndentationSelectorDelegate>>,
}

impl IndentationSelector {
    fn register(editor: &mut Editor, _window: Option<&mut Window>, cx: &mut Context<Editor>) {
        let editor_handle = cx.weak_entity();
        editor
            .register_action(move |_: &Toggle, window, cx| {
                Self::toggle(&editor_handle, window, cx);
            })
            .detach();
    }

    fn toggle(editor: &WeakEntity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((workspace, buffer)) = editor
            .update(cx, |editor, cx| {
                Some((editor.workspace()?, editor.active_buffer(cx)?))
            })
            .ok()
            .flatten()
        else {
            return;
        };

        workspace.update(cx, |workspace, cx| {
            workspace.toggle_modal(window, cx, move |window, cx| {
                IndentationSelector::new(buffer, window, cx)
            });
        })
    }

    fn new(buffer: Entity<Buffer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = LanguageSettings::for_buffer(buffer.read(cx), cx);
        let current = IndentationOverride {
            hard_tabs: settings.hard_tabs,
            tab_size: settings.tab_size,
        };
        let delegate = IndentationSelectorDelegate::new(cx.entity().downgrade(), buffer, current);
        let picker = cx.new(|cx| Picker::uniform_list(delegate, window, cx));
        Self { picker }
    }
}

impl Render for IndentationSelector {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context("IndentationSelector")
            .w(rems(24.))
            .child(self.picker.clone())
    }
}

impl Focusable for IndentationSelector {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.picker.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for IndentationSelector {}
impl ModalView for IndentationSelector {}

struct IndentationSelectorDelegate {
    indentation_selector: WeakEntity<IndentationSelector>,
    buffer: Entity<Buffer>,
    current: IndentationOverride,
    choices: Vec<IndentationChoice>,
    candidates: Arc<Vec<StringMatchCandidate>>,
    matches: Vec<StringMatch>,
    selected_index: usize,
}

impl IndentationSelectorDelegate {
    fn new(
        indentation_selector: WeakEntity<IndentationSelector>,
        buffer: Entity<Buffer>,
        current: IndentationOverride,
    ) -> Self {
        let mut choices = Vec::new();
        for hard_tabs in [false, true] {
            for tab_size in (1..=MAX_TAB_SIZE).filter_map(NonZeroU32::new) {
                choices.push(IndentationChoice::Indent(IndentationOverride {
                    hard_tabs,
                    tab_size,
                }));
            }
        }
        choices.push(IndentationChoice::DetectFromContent);

        let candidates = choices
            .iter()
            .enumerate()
            .map(|(id, choice)| StringMatchCandidate::new(id, &choice.label()))
            .collect::<Vec<_>>();
        let matches = candidates
            .iter()
            .map(|candidate| StringMatch {
                candidate_id: candidate.id,
                score: 0.,
                positions: Vec::new(),
                string: candidate.string.clone(),
            })
            .collect();
        let selected_index = choices
            .iter()
            .position(|choice| *choice == IndentationChoice::Indent(current))
            .unwrap_or(0);

        Self {
            indentation_selector,
            buffer,
            current,
            choices,
            candidates: Arc::new(candidates),
            matches,
            selected_index,
        }
    }
}

impl PickerDelegate for IndentationSelectorDelegate {
    type ListItem = ListItem;

    fn name() -> &'static str {
        "indentation selector"
    }

    fn placeholder_text(&self, _window: &mut Window, _cx: &mut App) -> Arc<str> {
        "Select indentation for this file…".into()
    }

    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        if let Some(choice) = self
            .matches
            .get(self.selected_index)
            .and_then(|string_match| self.choices.get(string_match.candidate_id))
        {
            self.buffer
                .update(cx, |buffer, cx| choice.apply(buffer, cx));
        }
        self.dismissed(window, cx);
    }

    fn dismissed(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.indentation_selector
            .update(cx, |_, cx| cx.emit(DismissEvent))
            .ok();
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(
        &mut self,
        ix: usize,
        _window: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) {
        self.selected_index = ix;
    }

    fn update_matches(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> gpui::Task<()> {
        let background = cx.background_executor().clone();
        let candidates = self.candidates.clone();
        cx.spawn_in(window, async move |this, cx| {
            let matches = match_strings(
                candidates,
                &query,
                false,
                true,
                100,
                Default::default(),
                background,
            )
            .await;

            this.update(cx, |this, cx| {
                let delegate = &mut this.delegate;
                delegate.selected_index = if query.is_empty() {
                    delegate
                        .choices
                        .iter()
                        .position(|choice| *choice == IndentationChoice::Indent(delegate.current))
                        .unwrap_or(0)
                } else {
                    0
                };
                delegate.matches = matches;
                cx.notify();
            })
            .ok();
        })
    }

    fn render_match(
        &self,
        ix: usize,
        selected: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> Option<Self::ListItem> {
        let string_match = self.matches.get(ix)?;
        let choice = self.choices.get(string_match.candidate_id)?;

        let mut list_item = ListItem::new(ix)
            .inset(true)
            .spacing(ListItemSpacing::Sparse)
            .toggle_state(selected)
            .child(HighlightedLabel::new(
                string_match.string.clone(),
                string_match.positions.clone(),
            ));

        if *choice == IndentationChoice::Indent(self.current) {
            list_item = list_item.end_slot(Icon::new(IconName::Check).color(Color::Muted));
        }

        Some(list_item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, UpdateGlobal as _, VisualTestContext};
    use project::{Project, ProjectPath};
    use serde_json::json;
    use util::{path, rel_path::rel_path};
    use workspace::{AppState, MultiWorkspace, Workspace};

    fn init_test(cx: &mut TestAppContext) -> Arc<AppState> {
        cx.update(|cx| {
            let app_state = AppState::test(cx);
            settings::init(cx);
            super::init(cx);
            editor::init(cx);
            app_state
        })
    }

    fn indentation(buffer: &Entity<Buffer>, cx: &mut VisualTestContext) -> (bool, u32) {
        cx.update(|_, cx| {
            let settings = LanguageSettings::for_buffer(buffer.read(cx), cx);
            (settings.hard_tabs, settings.tab_size.get())
        })
    }

    fn select_and_confirm(
        workspace: &Entity<Workspace>,
        choice: IndentationChoice,
        cx: &mut VisualTestContext,
    ) {
        cx.dispatch_action(Toggle);
        cx.run_until_parked();
        let picker = workspace.update(cx, |workspace, cx| {
            workspace
                .active_modal::<IndentationSelector>(cx)
                .expect("indentation selector should be open")
                .read(cx)
                .picker
                .clone()
        });
        picker.update_in(cx, |picker, window, cx| {
            let index = picker
                .delegate
                .matches
                .iter()
                .position(|string_match| {
                    picker.delegate.choices.get(string_match.candidate_id) == Some(&choice)
                })
                .expect("choice should be listed");
            picker.delegate.set_selected_index(index, window, cx);
            picker.delegate.confirm(false, window, cx);
        });
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, cx| {
            assert!(workspace.active_modal::<IndentationSelector>(cx).is_none());
        });
    }

    #[gpui::test]
    async fn test_indentation_selector_overrides_buffer_indentation(cx: &mut TestAppContext) {
        let app_state = init_test(cx);
        app_state
            .fs
            .as_fake()
            .insert_tree(
                path!("/test"),
                json!({ "two_spaces.rs": "fn a() {\n  if b {\n    c();\n  }\n}\n" }),
            )
            .await;

        let project = Project::test(app_state.fs.clone(), [path!("/test").as_ref()], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
        let workspace =
            multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());

        let worktree_id = project.update(cx, |project, cx| {
            project
                .worktrees(cx)
                .next()
                .expect("project should have a worktree")
                .read(cx)
                .id()
        });
        let item = workspace
            .update_in(cx, |workspace, window, cx| {
                workspace.open_path(
                    ProjectPath {
                        worktree_id,
                        path: rel_path("two_spaces.rs").into(),
                    },
                    None,
                    true,
                    window,
                    cx,
                )
            })
            .await
            .expect("file should open");
        cx.run_until_parked();
        let editor = cx.update(|_, cx| item.act_as::<Editor>(cx).expect("item is an editor"));
        let buffer = editor.read_with(cx, |editor, cx| {
            editor.active_buffer(cx).expect("editor has a buffer")
        });

        assert_eq!(indentation(&buffer, cx), (false, 2));

        select_and_confirm(
            &workspace,
            IndentationChoice::Indent(IndentationOverride {
                hard_tabs: true,
                tab_size: NonZeroU32::new(8).expect("non-zero"),
            }),
            cx,
        );
        assert_eq!(indentation(&buffer, cx), (true, 8));

        select_and_confirm(&workspace, IndentationChoice::DetectFromContent, cx);
        assert_eq!(indentation(&buffer, cx), (false, 2));
        buffer.read_with(cx, |buffer, _| {
            assert_eq!(buffer.indentation_override(), None);
        });
    }

    #[gpui::test]
    async fn test_detect_from_content_when_detection_is_disabled(cx: &mut TestAppContext) {
        let app_state = init_test(cx);
        cx.update(|cx| {
            settings::SettingsStore::update_global(cx, |store, cx| {
                store.update_user_settings(cx, |settings| {
                    settings.project.all_languages.defaults.detect_indentation = Some(false);
                });
            });
        });
        app_state
            .fs
            .as_fake()
            .insert_tree(
                path!("/test"),
                json!({ "tabs.rs": "fn a() {\n\tb();\n}\n" }),
            )
            .await;

        let project = Project::test(app_state.fs.clone(), [path!("/test").as_ref()], cx).await;
        let (multi_workspace, cx) =
            cx.add_window_view(|window, cx| MultiWorkspace::test_new(project.clone(), window, cx));
        let workspace =
            multi_workspace.read_with(cx, |multi_workspace, _| multi_workspace.workspace().clone());
        let worktree_id = project.update(cx, |project, cx| {
            project
                .worktrees(cx)
                .next()
                .expect("project should have a worktree")
                .read(cx)
                .id()
        });
        let item = workspace
            .update_in(cx, |workspace, window, cx| {
                workspace.open_path(
                    ProjectPath {
                        worktree_id,
                        path: rel_path("tabs.rs").into(),
                    },
                    None,
                    true,
                    window,
                    cx,
                )
            })
            .await
            .expect("file should open");
        cx.run_until_parked();
        let editor = cx.update(|_, cx| item.act_as::<Editor>(cx).expect("item is an editor"));
        let buffer = editor.read_with(cx, |editor, cx| {
            editor.active_buffer(cx).expect("editor has a buffer")
        });

        assert_eq!(indentation(&buffer, cx), (false, 4));
        select_and_confirm(&workspace, IndentationChoice::DetectFromContent, cx);
        assert_eq!(indentation(&buffer, cx), (true, 4));
    }

    #[test]
    fn test_indentation_label() {
        let four = NonZeroU32::new(4).expect("non-zero");
        assert_eq!(indentation_label(false, four), "Spaces: 4");
        assert_eq!(indentation_label(true, four), "Tab Size: 4");
    }
}
