use editor::Editor;
use gpui::{Entity, Subscription, WeakEntity};
use language::language_settings::LanguageSettings;
use ui::{Tooltip, prelude::*};
use workspace::{
    HideStatusItem, StatusBarSettings, StatusItemView, item::ItemHandle, item::Settings,
};

use crate::{IndentationSelector, Toggle, indentation_label};

#[derive(Default)]
pub struct IndentationIndicator {
    label: Option<SharedString>,
    active_editor: Option<WeakEntity<Editor>>,
    _observe_active_editor: Option<Subscription>,
}

impl IndentationIndicator {
    fn update(&mut self, editor: Entity<Editor>, _: &mut Window, cx: &mut Context<Self>) {
        self.label = None;
        self.active_editor = None;

        if let Some(buffer) = editor.read(cx).active_buffer(cx) {
            let settings = LanguageSettings::for_buffer(buffer.read(cx), cx);
            self.label = Some(indentation_label(settings.hard_tabs, settings.tab_size));
            self.active_editor = Some(editor.downgrade());
        }

        cx.notify();
    }
}

impl Render for IndentationIndicator {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !StatusBarSettings::get_global(cx).indentation_button {
            return div();
        }

        div().when_some(self.label.clone(), |el, label| {
            el.child(
                Button::new("change-indentation", label)
                    .label_size(LabelSize::Small)
                    .tab_index(0isize)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(editor) = this.active_editor.as_ref() {
                            IndentationSelector::toggle(editor, window, cx);
                        }
                    }))
                    .tooltip(|_window, cx| Tooltip::for_action("Select Indentation", &Toggle, cx)),
            )
        })
    }
}

impl StatusItemView for IndentationIndicator {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = active_pane_item.and_then(|item| item.downcast::<Editor>()) {
            self._observe_active_editor = Some(cx.observe_in(&editor, window, Self::update));
            self.update(editor, window, cx);
        } else {
            self.label = None;
            self._observe_active_editor = None;
        }
        cx.notify();
    }

    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        Some(HideStatusItem::new(|settings| {
            settings
                .status_bar
                .get_or_insert_default()
                .indentation_button = Some(false);
        }))
    }
}
