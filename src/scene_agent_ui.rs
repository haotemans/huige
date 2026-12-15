use crate::{Studio, theme, workspace::Workspace};
use gpui::{App, Context, Div, Entity, SharedString, Subscription, WeakEntity, Window, div, prelude::*, px, rgb};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
};
use huige_agent::creation_task::{Conversation, ConversationScope, IllustrationSnapshot, TaskDraft, TaskResult, TaskTarget, chat};
use huige_core::{creation_journal, scene_plan::ScenePlanReceipt, storage::LocalStore};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Clone, Copy)]
enum Speaker {
    User,
    Assistant,
    Activity,
}

pub(crate) struct SceneAgent {
    endpoint: Entity<InputState>,
    key: Entity<InputState>,
    _endpoint_change: Subscription,
    _key_change: Subscription,
    credential_revision: u64,
    model: Entity<InputState>,
    pub(crate) task: Entity<InputState>,
    history: bool,
    scroll: gpui::ScrollHandle,
    messages: Vec<(Speaker, String)>,
    conversation: Conversation,
    scope: Option<ConversationScope>,
    dialogue_receipt: Option<(usize, huige_core::skills::Dialogue, String)>,
    note_receipt: Option<(huige_core::scene_plan::SceneSnapshot, usize, String)>,
    working: bool,
    running_target: Option<String>,
    pending: Option<TaskResult>,
    pending_id: Option<i64>,
    cancel: Option<Arc<AtomicBool>>,
    prompt_receipt: Option<(IllustrationSnapshot, IllustrationSnapshot)>,
    receipt: Option<ScenePlanReceipt>,
    notice: Option<SharedString>,
    session_id: Option<i64>,
    transcript: creation_journal::Transcript,
    archive: Vec<creation_journal::Transcript>,
    expanded: Option<usize>,
    legacy: Vec<String>,
    journal_path: Option<PathBuf>,
    journal_error: bool,
}
impl SceneAgent {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let endpoint = cx.new(|cx| InputState::new(window, cx).placeholder("https://你的 API 地址/v1"));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("API Key · 不保存到磁盘"));
        let clear_key = key.clone();
        let endpoint_change = cx.subscribe_in(&endpoint, window, move |state, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                clear_key.update(cx, |input, cx| input.set_value("", window, cx));
                state.conversation = Conversation::default();
                state.scope = None;
                cx.notify();
            }
        });
        let key_change = cx.subscribe_in(&key, window, |state, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                state.credential_revision = state.credential_revision.wrapping_add(1);
                state.conversation = Conversation::default();
                state.scope = None;
                cx.notify();
            }
        });
        let journal_path = LocalStore::default_root().map(|p| p.join("agent/creation-session.sqlite"));
        let history = journal_path.as_deref().map(creation_journal::load).transpose();
        let recovered = journal_path.as_deref().map(creation_journal::load_pending).transpose();
        let pending_id = recovered.as_ref().ok().and_then(|r| r.as_ref()?.as_ref().map(|p| p.id));
        let restored = recovered.map(|r| r.flatten()).and_then(|record| {
            record.map(|p| huige_agent::proposal_recovery::decode(&p.payload)).transpose()
        });
        let journal_error = history.is_err() || restored.is_err();
        let pending = restored.ok().flatten();
        let notice = pending.as_ref().map(|_| "已恢复待确认提案，未自动应用".into());
        Self {
            endpoint,
            key,
            _endpoint_change: endpoint_change,
            _key_change: key_change,
            credential_revision: 0,
            model: cx.new(|cx| InputState::new(window, cx).placeholder("API 的对话模型 ID")),
            task: cx
                .new(|cx| InputState::new(window, cx).auto_grow(2, 4).placeholder("说说你的想法，或继续追问…")),
            history: false,
            scroll: gpui::ScrollHandle::new(),
            messages: Vec::new(),
            conversation: Conversation::default(),
            scope: None,
            note_receipt: None,
            dialogue_receipt: None,
            working: false,
            running_target: None,
            pending,
            pending_id,
            cancel: None,
            prompt_receipt: None,
            receipt: None,
            notice,
            session_id: None,
            transcript: Default::default(),
            archive: Vec::new(),
            expanded: None,
            legacy: history.ok().flatten().unwrap_or_default(),
            journal_path,
            journal_error,
        }
    }

    pub(crate) fn connection_inputs(&self) -> [&Entity<InputState>; 3] {
        [&self.endpoint, &self.key, &self.model]
    }

    pub(crate) fn connection_editable(&self) -> bool {
        !self.working
    }

    pub(crate) fn has_activity(&self) -> bool {
        self.working || self.pending.is_some()
    }

    pub(crate) fn toolbar_hint(&self) -> &'static str {
        if self.working {
            "Agent · 任务运行中"
        } else if self.pending.is_some() {
            "Agent · 提案待确认"
        } else {
            "Agent"
        }
    }

    fn keep_pending(&mut self, plan: TaskResult) -> std::io::Result<()> {
        let path = self.journal_path.as_deref()
            .ok_or_else(|| std::io::Error::other("找不到本地提案目录"))?;
        let payload = huige_agent::proposal_recovery::encode(&plan)?;
        huige_agent::proposal_recovery::decode(&payload)?;
        self.pending_id = creation_journal::replace_pending(path, self.pending_id, Some(&payload))?;
        self.pending = Some(plan);
        Ok(())
    }

    // Consume before calling any editor write. A crash between these steps fails closed:
    // an approval in progress is never replayed automatically at startup.
    fn consume_pending(&mut self) -> std::io::Result<()> {
        let path = self.journal_path.as_deref()
            .ok_or_else(|| std::io::Error::other("找不到本地提案目录"))?;
        let id = self.pending_id.ok_or_else(|| std::io::Error::other("找不到已保存的提案"))?;
        creation_journal::replace_pending(path, Some(id), None)?;
        self.pending_id = None;
        self.pending = None;
        Ok(())
    }

    fn retry_pending(&mut self, plan: TaskResult, error: std::io::Error) {
        self.notice = Some(match self.keep_pending(plan) {
            Ok(()) => error.to_string().into(),
            Err(save) => format!("{error}。提案未能重新保存：{save}").into(),
        });
    }

    fn outcome(&mut self, status: &str) {
        self.conversation.record_outcome(status);
        self.remember(status.into());
    }
    fn remember(&mut self, line: String) {
        self.message(Speaker::Activity, line);
    }
    fn message(&mut self, speaker: Speaker, content: String) {
        let label = match speaker {
            Speaker::User => "你",
            Speaker::Assistant => "绘格",
            Speaker::Activity => "进度",
        };
        let line = format!("{label} · {content}");
        self.messages.push((speaker, content));
        if self.messages.len() > 80 {
            self.messages.remove(0);
        }
        self.scroll.scroll_to_bottom();
        self.transcript.lines.push(line);
        if self.transcript.lines.len() > 80 {
            self.transcript.lines.remove(0);
        }
        if let Some(p) = self.journal_path.as_deref() {
            match creation_journal::save_chat(p, self.session_id, &self.transcript) {
                Ok(id) => self.session_id = Some(id),
                Err(_) => self.journal_error = true,
            }
        }
    }
}

impl Studio {
    pub(crate) fn render_agent_dock(
        &self,
        scene: Option<usize>,
        illustration: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.scene_agent.clone();
        let studio = cx.weak_entity();
        let view = state.read(cx);
        let label = if illustration {
            "插画 · 正负提示词".to_owned()
        } else if let Some(s) = scene {
            format!("第 {:02} 幕 · 分镜 {:02}", s + 1, self.storyboard.current.unwrap().1 + 1)
        } else if self.workspace == Workspace::Comic {
            format!("示例 · 第 {:02} 格对白", self.selected + 1)
        } else {
            format!("{} · 自由对话", self.workspace.label())
        };
        // Match the inspector width. Keep the target visible even when the message list scrolls.
        let inset = px(if width < 320. { 10. } else { 14. });
        let title = if view.history { "历史对话" } else { "创作助手" };
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_1()
            .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("new-chat")
                            .small()
                            .ghost()
                            .label("新对话")
                            .disabled(view.has_activity())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.scene_agent.update(cx, |v, cx| {
                                    v.conversation = Conversation::default();
                                    v.scope = None;
                                    v.messages.clear();
                                    v.notice = None;
                                    v.session_id = None;
                                    v.transcript = Default::default();
                                    v.history = false;
                                    v.task.update(cx, |i, cx| i.set_value("", window, cx));
                                    cx.notify();
                                })
                            })),
                    )
                    .child(
                        Button::new("history")
                            .small()
                            .ghost()
                            .label(if view.history { "返回" } else { "历史" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.scene_agent.update(cx, |v, cx| {
                                    v.history = !v.history;
                                    v.expanded = None;
                                    if v.history {
                                        if let Some(path) = &v.journal_path {
                                            match creation_journal::chats(path) {
                                                Ok(chats) => v.archive = chats,
                                                Err(_) => v.journal_error = true,
                                            }
                                        }
                                    }
                                    cx.notify();
                                })
                            })),
                    ),
            );
        let root = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(width))
            .h_full()
            .overflow_hidden()
            .bg(rgb(theme::SURFACE))
            .border_l_1()
            .border_color(rgb(theme::BORDER))
            .text_sm()
            .text_color(rgb(theme::TEXT))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .px(inset)
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .child(header)
                    .when(!view.history, |d| {
                        d.child(div().text_xs().text_color(rgb(theme::MUTED)).child(label))
                    }),
            )
            .when(view.journal_error, |body| {
                body.child(div().px(inset).py_1().text_xs().child("本地历史记录不可用"))
            });
        if view.history {
            return root.child(
                div().id("chat-history").flex_1().min_h_0().overflow_y_scroll().p(inset).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(theme::MUTED)).child(
                            if view.archive.is_empty() && view.legacy.is_empty() {
                                "暂无本机记录"
                            } else {
                                "仅本机查看，不会重新发送"
                            },
                        ))
                        .children(view.archive.iter().enumerate().map(|(index, chat)| {
                            let title = chat
                                .lines
                                .first()
                                .map(|s| s.chars().take(28).collect::<String>())
                                .unwrap_or_default();
                            let handle = state.clone();
                            let expanded = view.expanded == Some(index);
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .id(("transcript", index))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .cursor_pointer()
                                        .p_2()
                                        .rounded(px(6.))
                                        .bg(rgb(if expanded { theme::SELECTED } else { theme::TOOLBAR }))
                                        .hover(|d| d.bg(rgb(theme::SELECTED)))
                                        .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).small())
                                        .child(div().min_w_0().text_ellipsis().child(title))
                                        .on_click(move |_, _, cx| {
                                            handle.update(cx, |v, cx| {
                                                v.expanded =
                                                    if v.expanded == Some(index) { None } else { Some(index) };
                                                cx.notify();
                                            })
                                        }),
                                )
                                .when(expanded, |d| {
                                    d.children(chat.lines.iter().map(|s| div().p_1().child(s.clone())))
                                })
                        }))
                        .children(
                            view.legacy
                                .iter()
                                .rev()
                                .map(|line| div().p_2().rounded(px(6.)).bg(rgb(theme::TOOLBAR)).child(line.clone())),
                        ),
                ),
            );
        }
        let prompts = if illustration {
            ["帮我构思一幅雨后的城市插画", "保留构图，把光线改成黄昏", "检查正负提示词有没有冲突"]
        } else if scene.is_some() {
            ["帮我分析这一幕的叙事节奏", "把当前格的备注改成背影特写", "接着这一幕，再补两个分镜"]
        } else if self.workspace == Workspace::Comic {
            ["一起构思一个雨夜车站的故事", "这格对白能再含蓄一点吗？", "把这句对白改得更有悬念"]
        } else {
            ["一起构思一个雨夜车站的故事", "怎么用镜头表现紧张感？", "帮我设计一个有反差的角色"]
        };
        let transcript = div()
            .flex()
            .flex_col()
            .gap_3()
            .p(inset)
            .when(view.messages.is_empty(), |body| {
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_xs().text_color(rgb(theme::MUTED)).child(
                            if self.workspace != Workspace::Comic && !illustration {
                                "仅对话 · 在漫画或插画中可预览修改"
                            } else {
                                "先预览，确认后再修改"
                            },
                        ))
                        .children(prompts.into_iter().enumerate().map(|(i, prompt)| {
                            let input = view.task.clone();
                            div()
                                .id(("starter", i))
                                .px_3()
                                .py_2()
                                .rounded(px(6.))
                                .bg(rgb(theme::TOOLBAR))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(theme::SELECTED)))
                                .child(prompt)
                                .on_click(move |_, window, cx| {
                                    input.update(cx, |input, cx| input.set_value(prompt, window, cx))
                                })
                        })),
                )
            })
            .children(view.messages.iter().map(|(role, content)| {
                match role {
                    Speaker::User => {
                        div().ml_4().px_3().py_2().rounded(px(8.)).bg(rgb(theme::SELECTED)).child(content.clone())
                    }
                    Speaker::Assistant => div()
                        .mr_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().text_color(rgb(theme::ACCENT)).child("绘格"))
                        .child(content.clone()),
                    Speaker::Activity => {
                        div().pl_2().border_l_1().border_color(rgb(theme::BORDER)).text_xs()
                            .text_color(rgb(theme::MUTED)).child(content.clone())
                    }
                }
            }))
            .when(view.working, |body| {
                body.child(
                    div()
                        .text_color(rgb(theme::ACCENT))
                        .child(format!("正在思考 · {}", view.running_target.as_deref().unwrap_or_default())),
                )
            })
            .when(!view.working, |body| {
                body.child(panel(
                    &state,
                    &studio,
                    scene,
                    illustration,
                    (self.workspace == Workspace::Comic && scene.is_none()).then_some(self.selected + 1),
                    cx,
                ))
            });
        let ready = !view.endpoint.read(cx).value().trim().is_empty()
            && !view.key.read(cx).value().trim().is_empty()
            && !view.model.read(cx).value().trim().is_empty();
        root.child(
            div()
                .id("messages")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&view.scroll)
                .child(transcript),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_2()
                .px(inset)
                .py_2()
                .border_t_1()
                .border_color(rgb(theme::BORDER))
                .children(
                    view.notice.iter().map(|msg| div().text_xs().text_color(rgb(theme::MUTED)).child(msg.clone())),
                )
                .child(Input::new(&view.task).w_full())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            Button::new("agent-local-tools").ghost().small().label("内置工具").on_click(
                                cx.listener(|this, _, window, cx| this.open_local_agent_tools(window, cx)),
                            ),
                        )
                        .when(view.working, |row| {
                            row.child(Button::new("stop").small().outline().label("停止").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.scene_agent.update(cx, |v, cx| {
                                        if let Some(c) = &v.cancel {
                                            c.store(true, Ordering::Relaxed);
                                        }
                                        v.notice = Some("已停止后续调用，等待当前请求结束".into());
                                        cx.notify();
                                    })
                                },
                            )))
                        })
                        .when(!view.working, |row| {
                            row.child(
                                Button::new("send")
                                    .small()
                                    .primary()
                                    .label(if ready { "发送" } else { "设置模型" })
                                    .on_click(cx.listener(|this, _, window, cx| this.ask_scene_agent(window, cx))),
                            )
                        }),
                ),
        )
    }

    fn illustration_prompt_snapshot(&self, cx: &App) -> std::io::Result<IllustrationSnapshot> {
        if self.workspace != Workspace::Illustration {
            return Err(std::io::Error::other("请回到插画工作区"));
        }
        let model = self
            .model
            .read(cx)
            .selected_value()
            .copied()
            .ok_or_else(|| std::io::Error::other("请选择生图模型"))?;
        Ok(IllustrationSnapshot {
            model: model.into(),
            positive: self.prompt.read(cx).value().to_string(),
            negative: self.negative.read(cx).value().to_string(),
        })
    }

    fn put_illustration_prompt(
        &mut self,
        next: &IllustrationSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        self.storyboard.apply(
            crate::Command::Prompt { positive: next.positive.clone(), negative: next.negative.clone() },
            crate::Origin::Agent,
        )?;
        self.prompt.update(cx, |input, cx| input.set_value(next.positive.clone(), window, cx));
        self.negative.update(cx, |input, cx| input.set_value(next.negative.clone(), window, cx));
        self.inspector = 0;
        cx.notify();
        Ok(())
    }

    pub(crate) fn ask_scene_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.scene_agent.clone();
        if !self.agent_dock_open || self.settings_open || state.read(cx).working || state.read(cx).history {
            return;
        }
        let agent = state.read(cx);
        if agent.endpoint.read(cx).value().trim().is_empty()
            || agent.key.read(cx).value().trim().is_empty()
            || agent.model.read(cx).value().trim().is_empty()
        {
            self.settings_open = true;
            cx.notify();
            return;
        }
        let input = (|| -> std::io::Result<_> {
            let snapshot = if self.workspace == Workspace::Illustration {
                TaskTarget::Illustration(self.illustration_prompt_snapshot(cx)?)
            } else if self.workspace == Workspace::Comic && self.storyboard.current.is_some() {
                if !self.can_leave_story_panel(cx) {
                    return Err(std::io::Error::other("请先保存或还原分镜草稿"));
                }
                TaskTarget::Comic(self.active_story_scene()?)
            } else {
                if self.workspace == Workspace::Comic {
                    TaskTarget::Sample {
                        panel: self.selected + 1,
                        dialogue: self
                            .storyboard
                            .text
                            .dialogues
                            .inspect(self.selected)
                            .map_err(std::io::Error::other)?
                            .clone(),
                    }
                } else {
                    TaskTarget::Chat(self.workspace.label().into())
                }
            };
            let agent = state.read(cx);
            Ok((
                snapshot,
                agent.endpoint.read(cx).value().to_string(),
                agent.key.read(cx).value().to_string(),
                agent.model.read(cx).value().to_string(),
                agent.task.read(cx).value().to_string(),
            ))
        })();
        let (snapshot, endpoint, key, model, task) = match input {
            Ok(input) => input,
            Err(error) => {
                state.update(cx, |view, cx| {
                    view.notice = Some(error.to_string().into());
                    cx.notify();
                });
                return;
            }
        };
        if task.trim().is_empty() || task.chars().count() > 4000 {
            state.update(cx, |view, cx| {
                view.notice = Some("请输入 1–4000 字的消息".into());
                cx.notify();
            });
            return;
        }
        let target_label = match &snapshot {
            TaskTarget::Sample { panel, .. } => format!("示例第 {panel} 格"),
            TaskTarget::Chat(label) => format!("{label} · 自由对话"),
            TaskTarget::Comic(scene) => {
                if let Err(error) = huige_agent::creation_task::check_scene_target(&task, scene.scene_number()) {
                    state.update(cx, |view, cx| {
                        view.notice = Some(error.to_string().into());
                        cx.notify();
                    });
                    return;
                }
                format!("第 {:02} 幕", scene.scene_number())
            }
            TaskTarget::Illustration(image) => format!("插画提示词 · {}", image.model),
        };
        let credential_revision = state.read(cx).credential_revision;
        let scope = ConversationScope::new(&endpoint, &model, credential_revision, &snapshot);
        if state.read(cx).pending.is_some() && state.read(cx).scope.as_ref() != Some(&scope) {
            state.update(cx, |v, cx| {
                v.notice = Some("请先处理原目标的提案，或返回原目标继续讨论".into());
                cx.notify();
            });
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let delivery_token = cancel.clone();
        let task = task.trim().to_owned();
        let question = task.clone();
        let history = state.update(cx, |view, cx| {
            let changed = scope.bind(&mut view.scope, &mut view.conversation);
            if changed && !view.messages.is_empty() {
                view.remember(format!("从这里开始新的模型上下文：{target_label}"));
            }
            view.conversation.selected_panel = self.storyboard.current.map(|(_, p)| p + 1);
            view.message(Speaker::User, task.clone());
            view.task.update(cx, |input, cx| input.set_value("", window, cx));
            view.cancel = Some(cancel);
            view.working = true;
            view.running_target = Some(target_label);
            view.notice = None;
            cx.notify();
            view.conversation.clone()
        });
        let sent_endpoint = endpoint.clone();
        let sent_model = model.clone();
        let (send_step, receive_step) = mpsc::channel();
        let executor = cx.background_executor().clone();
        let job = cx.background_spawn(async move {
            chat(
                snapshot,
                &endpoint,
                &key,
                &model,
                &task,
                &history,
                || token.load(Ordering::Relaxed),
                move |step| {
                    let _ = send_step.send(step);
                },
            )
        });
        cx.spawn(async move |studio, cx| {
            loop {
                match receive_step.try_recv() {
                    Ok(step) => {
                        let _ = studio.update(cx, |_, cx| {
                            state.update(cx, |view, cx| {
                                view.remember(step);
                                cx.notify();
                            })
                        });
                    }
                    Err(mpsc::TryRecvError::Empty) => executor.timer(Duration::from_millis(130)).await,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            let result = job.await;
            let _ = studio.update(cx, |_, cx| {
                state.update(cx, |view, cx| {
                    view.working = false;
                    view.running_target = None;
                    view.cancel = None;
                    if delivery_token.load(Ordering::Relaxed) {
                        view.notice = Some("任务已停止，未应用改动".into());
                        cx.notify();
                        return;
                    }
                    if view.endpoint.read(cx).value().as_ref() != sent_endpoint.as_str()
                        || view.model.read(cx).value().as_ref() != sent_model.as_str()
                        || view.credential_revision != credential_revision
                    {
                        view.notice = Some("API 连接或对话模型已更改，未保留旧回复".into());
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok(plan) => {
                            let answer = match &plan.draft {
                                TaskDraft::Dialogue { panel, text, .. } => {
                                    format!("第 {panel} 格对白提案，等你确认。{text}")
                                }
                                TaskDraft::Reply(text) => text.clone(),
                                TaskDraft::Comic(plan) => format!(
                                    "拟新增 {} 格，等你确认。{}",
                                    plan.additions().len(),
                                    plan.additions().join(" / ")
                                ),
                                TaskDraft::Note { panel, text, .. } => {
                                    format!("拟修改第 {panel} 格备注，等你确认。{text}")
                                }
                                TaskDraft::Illustration { positive, negative, .. } => format!(
                                    "提示词提案，等你确认。正向 {positive}，负向 {}",
                                    negative.as_deref().unwrap_or("保持原样")
                                ),
                            };
                            if matches!(plan.draft, TaskDraft::Reply(_)) {
                                view.conversation.push(question, answer.clone());
                                view.message(Speaker::Assistant, answer);
                                view.notice = None;
                            } else {
                                match view.keep_pending(plan) {
                                    Ok(()) => {
                                        view.conversation.push(question, answer);
                                        view.message(
                                            Speaker::Assistant,
                                            "提案准备好了。你可以确认应用，也可以继续告诉我怎么调整。".into(),
                                        );
                                        view.notice = None;
                                    }
                                    Err(e) => view.notice = Some(format!("没有保存新提案：{e}").into()),
                                }
                            }
                        }
                        Err(error) => {
                            view.remember("发送失败，上一条消息可在历史中查看。".into());
                            view.notice = Some(error.to_string().into());
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn apply_pending_scene_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.scene_agent.clone();
        let Some(result) = state.read(cx).pending.clone() else {
            return;
        };
        if state.read(cx).working {
            return;
        }
        match state.update(cx, |v, _| v.consume_pending()) {
            Ok(()) => {}
            Err(e) => {
                state.update(cx, |v, cx| {
                    v.notice = Some(e.to_string().into());
                    cx.notify();
                });
                return;
            }
        }
        let retry = result.clone();
        match result.draft {
            TaskDraft::Reply(_) => return,
            TaskDraft::Dialogue { panel, before, text } => {
                let result = self.change_dialogue(panel, &before, text, window, cx);
                state.update(cx, |v, cx| {
                    match result {
                        Ok(after) => {
                            v.dialogue_receipt = Some((panel, after, before.text));
                            v.outcome("已修改示例对白");
                            v.notice = None;
                        }
                        Err(e) => v.retry_pending(retry, e),
                    }
                    cx.notify();
                });
            }
            TaskDraft::Note { before, panel, text } => {
                let previous = before.notes()[panel - 1].clone();
                let result = self.change_note(&before, panel, text, window, cx);
                state.update(cx, |view, cx| {
                    match result {
                        Ok(after) => {
                            view.note_receipt = Some((after, panel, previous));
                            view.outcome(&format!("已修改第 {panel} 格备注"));
                            view.notice = None;
                        }
                        Err(e) => view.retry_pending(retry, e),
                    }
                    cx.notify();
                });
            }
            TaskDraft::Comic(plan) => {
                let result = self.commit_story_scene_plan(&plan, window, cx);
                state.update(cx, |view, cx| {
                    match result {
                        Ok(receipt) => {
                            view.receipt = Some(receipt);
                            let status = format!("已写回 {} 个分镜画布", plan.additions().len());
                            view.outcome(&status);
                            view.notice = Some(status.into());
                        }
                        Err(error) => view.retry_pending(retry, error),
                    }
                    cx.notify();
                });
            }
            TaskDraft::Illustration { before, positive, negative } => {
                let result = self.illustration_prompt_snapshot(cx).and_then(|current| {
                    if current != before {
                        return Err(std::io::Error::other("生图模型或提示词已修改，请重新生成提案"));
                    }
                    let next = IllustrationSnapshot {
                        model: before.model.clone(),
                        positive,
                        negative: negative.unwrap_or_else(|| before.negative.clone()),
                    };
                    self.put_illustration_prompt(&next, window, cx)?;
                    Ok(next)
                });
                state.update(cx, |view, cx| {
                    match result {
                        Ok(next) => {
                            view.prompt_receipt = Some((before, next));
                            view.outcome("提示词已应用，未出图");
                            view.notice = Some("提示词已应用，未出图".into());
                        }
                        Err(error) => view.retry_pending(retry, error),
                    }
                    cx.notify();
                });
            }
        }
    }

    fn change_dialogue(
        &mut self,
        panel: usize,
        before: &huige_core::skills::Dialogue,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<huige_core::skills::Dialogue> {
        if self.workspace != Workspace::Comic
            || self.storyboard.current.is_some()
            || self.selected + 1 != panel
            || self.storyboard.text.dialogues.inspect(self.selected).ok() != Some(before)
            || self.inputs[self.selected].read(cx).value().as_ref() != before.text
        {
            return Err(std::io::Error::other("当前分镜或对白已改变，未覆盖"));
        }
        self.storyboard.apply(crate::Command::Dialogue { panel, text: text.clone() }, crate::Origin::Agent)?;
        self.inputs[self.selected].update(cx, |input, cx| input.set_value(text, window, cx));
        self.last_agent_edit[self.selected] = None;
        Ok(self.storyboard.text.dialogues.inspect(self.selected).unwrap().clone())
    }

    fn undo_dialogue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.scene_agent.clone();
        let Some((panel, after, previous)) = state.read(cx).dialogue_receipt.clone() else { return };
        let result = self.change_dialogue(panel, &after, previous, window, cx);
        state.update(cx, |v, cx| {
            match result {
                Ok(_) => {
                    v.dialogue_receipt = None;
                    v.outcome("已撤销示例对白修改");
                    v.notice = None;
                }
                Err(e) => v.notice = Some(e.to_string().into()),
            }
            cx.notify();
        });
    }

    fn change_note(
        &mut self,
        before: &huige_core::scene_plan::SceneSnapshot,
        panel: usize,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<huige_core::scene_plan::SceneSnapshot> {
        if self.workspace != Workspace::Comic
            || !self.can_leave_story_panel(cx)
            || self.active_story_scene()? != *before
        {
            return Err(std::io::Error::other("请检查当前幕与草稿，分镜有变化时需重新生成提案"));
        }
        self.storyboard
            .apply(crate::Command::Note { scene: before.scene_number(), panel, text }, crate::Origin::Agent)?;
        self.storyboard.reload_note(window, cx);
        self.active_story_scene()
    }

    fn undo_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.scene_agent.clone();
        let Some((after, panel, previous)) = state.read(cx).note_receipt.clone() else { return };
        let result = self.change_note(&after, panel, previous, window, cx);
        state.update(cx, |view, cx| {
            match result {
                Ok(_) => {
                    view.note_receipt = None;
                    view.outcome("已撤销备注修改");
                    view.notice = None;
                }
                Err(e) => view.notice = Some(e.to_string().into()),
            }
            cx.notify();
        });
    }

    fn undo_prompt_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.scene_agent.clone();
        let Some((before, after)) = state.read(cx).prompt_receipt.clone() else {
            return;
        };
        let ok = self.illustration_prompt_snapshot(cx).is_ok_and(|now| now == after);
        let ok = ok && self.put_illustration_prompt(&before, window, cx).is_ok();
        state.update(cx, |view, cx| {
            view.notice = Some(
                if ok {
                    view.prompt_receipt = None;
                    view.outcome("已复原提示词");
                    "已复原提示词"
                } else {
                    "提示词或模型已改变，未覆盖新内容"
                }
                .into(),
            );
            cx.notify();
        });
    }

    fn undo_applied_scene_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.scene_agent.clone();
        let Some(receipt) = state.read(cx).receipt.clone() else {
            return;
        };
        let result = self.revert_story_scene_plan(&receipt, window, cx);
        state.update(cx, |view, cx| {
            match result {
                Ok(()) => {
                    view.receipt = None;
                    view.outcome("已撤销分镜新增");
                    view.notice = Some("已撤销最近一次 Agent 新增".into());
                }
                Err(error) => {
                    view.notice = Some(error.to_string().into());
                }
            }
            cx.notify();
        });
    }
}

fn panel(
    state: &Entity<SceneAgent>,
    studio: &WeakEntity<Studio>,
    scene: Option<usize>,
    illustration: bool,
    selected: Option<usize>,
    cx: &App,
) -> Div {
    let view = state.read(cx);
    let apply = studio.clone();
    let undo = studio.clone();
    let discard = state.clone();
    let undo_prompt = studio.clone();
    let undo_note = studio.clone();
    let undo_dialogue = studio.clone();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .text_sm()
        .when(selected.is_some() && view.dialogue_receipt.is_some(), |body| {
            body.child(Button::new("undo-dialogue").small().outline().label("撤销对白修改").on_click(
                move |_, window, cx| {
                    let _ = undo_dialogue.update(cx, |this, cx| this.undo_dialogue(window, cx));
                },
            ))
        })
        .when(!illustration && view.note_receipt.is_some(), |body| {
            body.child(Button::new("undo-note").small().outline().label("撤销备注修改").on_click(
                move |_, window, cx| {
                    let _ = undo_note.update(cx, |this, cx| this.undo_note(window, cx));
                },
            ))
        })
        .when_some(view.pending.as_ref(), |box_, result| {
            let target_message = match &result.draft {
                TaskDraft::Dialogue { panel, .. } if Some(*panel) != selected => {
                    Some(format!("请返回示例第 {panel} 格确认"))
                }
                TaskDraft::Note { before, .. } if scene.map(|s| s + 1) != Some(before.scene_number()) => {
                    Some(format!("请返回第 {} 幕确认", before.scene_number()))
                }
                TaskDraft::Comic(plan) if scene.map(|s| s + 1) != Some(plan.source().scene_number()) => {
                    Some(format!("返回第 {:02} 幕即可继续确认，无需重新请求", plan.source().scene_number()))
                }
                TaskDraft::Illustration { .. } if !illustration => Some("返回插画即可继续确认".into()),
                _ => None,
            };
            let can_apply = target_message.is_none();
            let preview = match &result.draft {
                TaskDraft::Reply(_) => div(),
                TaskDraft::Dialogue { panel, before, text } => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(format!("第 {panel} 格 · 对白"))
                    .child(div().text_color(rgb(theme::MUTED)).child(format!("原句 · {}", before.text)))
                    .child(div().bg(rgb(theme::SELECTED)).p_2().rounded(px(6.)).child(text.clone())),
                TaskDraft::Note { before, panel, text } => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(format!("第 {} 幕 · 分镜 {panel}", before.scene_number()))
                    .child(
                        div()
                            .text_color(rgb(theme::MUTED))
                            .child(format!("原备注 · {}", before.notes()[panel - 1])),
                    )
                    .child(div().bg(rgb(theme::SELECTED)).p_2().rounded(px(6.)).child(format!("新备注 · {text}"))),
                TaskDraft::Comic(plan) => {
                    let from = plan.source().existing_count();
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(format!(
                            "第 {:02} 幕 · 保留 {} 格，新增 {} 格",
                            plan.source().scene_number(),
                            from,
                            plan.additions().len()
                        ))
                        .children(plan.additions().iter().enumerate().map(|(i, note)| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .p_2()
                                .rounded(px(6.))
                                .bg(rgb(theme::TOOLBAR))
                                .child(format!("＋ 分镜 {:02} · {note}", from + i + 1))
                                .when_some(plan.drawings().get(i), |card, canvas| {
                                    card.child(crate::storyboard_ui::render_panel_canvas(canvas, 144., 111., None))
                                })
                        }))
                }
                TaskDraft::Illustration { before, positive, negative } => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(format!("{} · 正向提示词", before.model))
                    .child(div().bg(rgb(theme::TOOLBAR)).p_2().rounded(px(6.)).child(positive.clone()))
                    .child(div().text_xs().text_color(rgb(theme::MUTED)).child("负向提示词"))
                    .child(negative.clone().unwrap_or_else(|| "保持原样".into())),
            };
            box_.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .when(!result.steps.is_empty(), |d| {
                        d.child(div().text_xs().text_color(rgb(theme::MUTED)).child(result.steps.join(" → ")))
                    })
                    .child(div().id("scene-agent-preview").max_h(px(180.)).overflow_y_scroll().child(preview))
                    .children(target_message.into_iter().map(|label| div().text_sm().child(label)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .when(can_apply, |row| {
                                row.child(
                                    Button::new("scene-agent-apply").small().primary().label("确认应用").on_click(
                                        move |_, window, cx| {
                                            let _ = apply
                                                .update(cx, |this, cx| this.apply_pending_scene_plan(window, cx));
                                        },
                                    ),
                                )
                            })
                            .child(Button::new("scene-agent-discard").small().ghost().label("丢弃提案").on_click(
                                move |_, _, cx| {
                                    discard.update(cx, |view, cx| {
                                        match view.consume_pending() {
                                            Ok(()) => {
                                                view.outcome("已丢弃提案");
                                                view.notice = None;
                                            }
                                            Err(e) => view.notice = Some(e.to_string().into()),
                                        }
                                        cx.notify();
                                    })
                                },
                            )),
                    ),
            )
        })
        .when(illustration && view.prompt_receipt.is_some(), |box_| {
            box_.child(Button::new("prompt-agent-undo").small().outline().label("撤销提示词应用").on_click(
                move |_, window, cx| {
                    let _ = undo_prompt.update(cx, |this, cx| this.undo_prompt_agent(window, cx));
                },
            ))
        })
        .when(!illustration && view.receipt.is_some(), |box_| {
            box_.child(
                Button::new("scene-agent-undo").small().outline().label("撤销最近一次 Agent 新增").on_click(
                    move |_, window, cx| {
                        let _ = undo.update(cx, |this, cx| this.undo_applied_scene_plan(window, cx));
                    },
                ),
            )
        })
}
