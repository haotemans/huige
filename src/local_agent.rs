use crate::{Studio, theme, workspace::Workspace};
use gpui::{Context, SharedString, Window, div, prelude::*, px, rgb};
use gpui_component::{
    Sizable, WindowExt,
    button::Button,
    input::Input,
};
use huige_core::{
    agent_tools::{EmptyArgs, SelectedPanel, ToolCall, ToolContext, ToolResult, dispatch},
    skills::{Skill, SkillResult},
};

#[derive(Clone, Copy)]
enum LocalSkill {
    Read,
    Apply,
    Undo,
    Format,
}

impl Studio {
    pub fn open_local_agent_tools(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let studio = cx.weak_entity();
        let input = self.agent_input.clone();
        let output = self.agent_output.clone();
        let writer = self.prompt_writer.clone();
        let brief = self.prompt_brief.clone();
        writer.update(cx, |state, _| state.visible = false);
        let comic = self.workspace == Workspace::Comic && self.storyboard.current.is_none();
        let panel = self.selected;
        output.update(cx, |message, _| {
            *message = if comic {
                format!("当前分镜：第 {} 格", panel + 1).into()
            } else {
                "可整理提示词；离线对白工具仅适用于四格示例。".into()
            };
        });
        window.open_dialog(cx, move |dialog, window, cx| {
            let viewport_width: f32 = window.viewport_size().width.into();
            if writer.read(cx).visible {
                return dialog.title("Agent")
                    .w(px((viewport_width - 32.).clamp(160., 580.)))
                    .overlay_closable(false)
                    .child(crate::agent_prompt_writer::panel(&brief, &writer, &studio, cx));
            }
            let result = output.read(cx).clone();
            let open_writer = writer.clone();
            let first_field = brief.clone();
            let tools = [
                ("read-dialogue", "读取对白", LocalSkill::Read),
                ("apply-dialogue", "应用为对白", LocalSkill::Apply),
                ("undo-dialogue", "撤销助手改动", LocalSkill::Undo),
                ("format-prompt", "整理提示词", LocalSkill::Format),
            ].into_iter().filter(|(_, _, skill)| comic || matches!(skill, LocalSkill::Format))
                .map(|(id, label, skill)| {
                    let target = studio.clone();
                    Button::new(id).small().outline().label(label)
                        .on_click(move |_, window, cx| {
                            let _ = target.update(cx, |this, cx| this.run_local_skill(skill, window, cx));
                        })
                }).collect::<Vec<_>>();
            dialog.title("Agent")
                .w(px((viewport_width - 32.).clamp(160., 520.)))
                .overlay_closable(false)
                .child(div().flex().flex_col().gap_3()
                    .child(div().flex().items_center().justify_between().gap_2()
                        .child(div().text_xs().text_color(rgb(theme::MUTED)).child("内置 Skills · 不联网"))
                        .child(Button::new("open-prompt-writer").small().outline().label("写提示词")
                            .on_click(move |_, window, cx| {
                                open_writer.update(cx, |state, cx| {
                                    state.visible = true;
                                    cx.notify();
                                });
                                first_field.update(cx, |input, cx| input.focus(window, cx));
                            })))
                    .child(Input::new(&input).w_full())
                    .child(div().flex().flex_wrap().gap_2().children(tools))
                    .child(div().id("local-skill-result").max_h(px(110.)).overflow_y_scroll()
                        .text_sm().text_color(rgb(theme::MUTED)).child(result)))
        });
        self.agent_input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn run_local_skill(&mut self, action: LocalSkill, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.selected;
        let draft = self.agent_input.read(cx).value();
        if matches!(action, LocalSkill::Read) {
            let selected = (self.workspace == Workspace::Comic && self.storyboard.current.is_none())
                .then(|| self.storyboard.text.dialogues.inspect(panel).ok().map(|dialogue| SelectedPanel::Sample { index: panel, dialogue })).flatten();
            let message: SharedString = match dispatch(ToolCall::ReadSelectedPanel(EmptyArgs {}),
                ToolContext { catalog: None, selected }) {
                Ok(ToolResult::Panel { panel, text, .. }) => format!("第 {panel} 格 · {text}").into(),
                Err(error) => error.into(),
                _ => unreachable!(),
            };
            self.agent_output.update(cx, |result, _| *result = message);
            cx.notify();
            return;
        }
        let mut book = self.storyboard.text.dialogues.clone();
        let result = match action {
            LocalSkill::Format => book.run(Skill::NormalizeNovelAi(draft.as_ref())),
            _ if self.workspace != Workspace::Comic || self.storyboard.current.is_some() => Err("离线对白工具仅适用于四格示例。".into()),
            LocalSkill::Read => unreachable!(),
            LocalSkill::Apply => match self.storyboard.text.dialogues.inspect(panel).map(|d| d.revision) {
                Ok(expected_revision) => book.run(Skill::SetDialogue {
                    panel, expected_revision, text: draft.as_ref(),
                }),
                Err(error) => Err(error.into()),
            },
            LocalSkill::Undo => match self.last_agent_edit.get(panel).and_then(Option::as_ref) {
                Some(edit) if edit.panel == panel => book.run(Skill::UndoDialogue(edit)),
                _ => Err("当前分镜没有可撤销的助手改动。".into()),
            },
        };
        let message: SharedString = match result {
            Ok(SkillResult::Prompt(prompt)) => {
                self.agent_input.update(cx, |input, cx| input.set_value(prompt, window, cx));
                "已整理草稿。没有改动画布或发送请求。".into()
            }
            Ok(SkillResult::Dialogue { panel, snapshot, edit }) => {
                let command = crate::Command::Dialogue {panel:panel+1,text:snapshot.text.clone()};
                if let Err(error) = self.storyboard.apply(command,crate::Origin::Agent) {
                    self.agent_output.update(cx, |result, _| *result = error.to_string().into());
                    cx.notify();
                    return;
                }
                self.inputs[panel].update(cx, |input, cx| input.set_value(snapshot.text, window, cx));
                self.last_agent_edit[panel] = edit;
                let label = if matches!(action, LocalSkill::Undo) { "已撤销改动" } else { "对白已更新" };
                format!("第 {} 格 · {label}", panel + 1).into()
            },
            Err(error) => error.into(),
        };
        self.agent_output.update(cx, |result, _| *result = message);
        cx.notify();
    }
}
