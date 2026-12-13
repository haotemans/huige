use crate::{Studio, theme, workspace::Workspace};
use gpui::{Context, Div, Entity, SharedString, Window, div, prelude::*, px, rgb};
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use huige_core::{
    diary::{Diary, Entry, MAX_CHARS},
    storage::LocalStore,
};

pub(crate) struct DiaryUi {
    pub(crate) open: bool,
    pub(crate) input: Entity<InputState>,
    db: Option<Diary>,
    day: Option<String>,
    today: Option<String>,
    entry: Option<Entry>,
    days: Vec<String>,
    notice: Option<SharedString>,
    conflict: bool,
    confirm_reset: bool,
}

impl DiaryUi {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        Self {
            open: false,
            input: cx.new(|cx| {
                InputState::new(window, cx)
                    .auto_grow(8, 16)
                    .placeholder("今天画了什么？下次从哪里接着做？")
            }),
            db: None,
            day: None,
            today: None,
            entry: None,
            days: Vec::new(),
            notice: None,
            conflict: false,
            confirm_reset: false,
        }
    }

    pub(crate) fn clear_reset_confirmation(&mut self) {
        if self.confirm_reset {
            self.notice = None;
        }
        self.confirm_reset = false;
    }

    pub(crate) fn on_input_change(&mut self) {
        self.clear_reset_confirmation();
        if !self.conflict {
            self.notice = None;
        }
    }

    fn dirty(&self, cx: &gpui::App) -> bool {
        let text = self.input.read(cx).value();
        let saved = self.entry.as_ref().map_or("", |e| e.body.as_str());
        text.as_ref() != saved
    }

    fn ensure_store(&mut self) -> std::io::Result<()> {
        if self.db.is_none() {
            let root = LocalStore::default_root()
                .ok_or_else(|| std::io::Error::other("找不到绘格的数据目录"))?;
            self.db = Some(Diary::open(&root)?);
        }
        Ok(())
    }

    fn load(&mut self, day: Option<String>, window: &mut Window, cx: &mut Context<Studio>) {
        let result = (|| {
            self.ensure_store()?;
            let db = self.db.as_ref().unwrap();
            let today = db.today()?;
            let day = day.unwrap_or_else(|| today.clone());
            Ok::<_, std::io::Error>((db.load(&day)?, db.days()?, day, today))
        })();
        match result {
            Ok((entry, days, day, today)) => {
                self.today = Some(today);
                let body = entry
                    .as_ref()
                    .map(|entry| entry.body.clone())
                    .unwrap_or_default();
                self.entry = entry;
                self.days = days;
                self.day = Some(day);
                self.conflict = false;
                self.confirm_reset = false;
                self.input
                    .update(cx, |input, cx| input.set_value(body, window, cx));
                self.notice = None;
            }
            Err(_) => self.notice = Some("无法读取云团日记，草稿未改动。".into()),
        }
        cx.notify();
    }

    fn select(&mut self, day: Option<String>, window: &mut Window, cx: &mut Context<Studio>) {
        if day.is_some() && day == self.day {
            return;
        }
        if self.dirty(cx) || self.conflict {
            self.notice = Some("请先保存或还原当前草稿。".into());
            cx.notify();
            return;
        }
        self.load(day, window, cx);
    }

    fn save(&mut self, cx: &mut Context<Studio>) {
        let (Some(db), Some(day)) = (&self.db, &self.day) else {
            return;
        };
        let body = self.input.read(cx).value();
        let expected = self.entry.as_ref().map(|e| e.revision);
        match db.save(day, &body, expected) {
            Ok(entry) => {
                if !self.days.contains(&entry.day) {
                    self.days.push(entry.day.clone());
                    self.days.sort_unstable_by(|a, b| b.cmp(a));
                }
                self.entry = Some(entry);
                self.conflict = false;
                self.confirm_reset = false;
                self.notice = Some("已保存在本机".into());
            }
            Err(e) => {
                self.conflict = e.kind() == std::io::ErrorKind::WouldBlock;
                self.notice = Some(match e.kind() {
                    std::io::ErrorKind::WouldBlock => {
                        "另一个窗口已保存新版本。草稿保留，可先复制，再还原读取新版。".into()
                    }
                    std::io::ErrorKind::InvalidInput => e.to_string().into(),
                    _ => "保存失败，草稿仍在。".into(),
                });
            }
        }
        cx.notify();
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Studio>) {
        if self.confirm_reset {
            self.load(self.day.clone(), window, cx);
        } else {
            self.confirm_reset = true;
            self.notice = Some("再次点「确认还原」会丢弃当前草稿。".into());
            cx.notify();
        }
    }
}

fn append_marker(existing: &str, marker: &str) -> String {
    if existing.trim().is_empty() {
        return marker.to_owned();
    }
    let separator = if existing.ends_with('\n') { "" } else { "\n" };
    format!("{existing}{separator}{marker}")
}

impl Studio {
    pub(crate) fn diary_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("open-yuntuan-diary")
            .ghost()
            .small()
            .w(px(34.))
            .h(px(34.))
            .icon(Icon::empty().path("icons/yuntuan-diary.svg"))
            .tooltip("云团日记")
            .tab_stop(true)
            .on_click(cx.listener(|this, _, window, cx| {
                if this.diary.day.is_none() {
                    this.diary.load(None, window, cx);
                } else if let Some(db) = &this.diary.db {
                    this.diary.today = db.today().ok();
                }
                this.diary.open = true;
                cx.notify();
            }))
    }

    fn insert_diary_marker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // This is just a user-inserted marker, never a copy of project content or a provider result.
        let marker = match (self.workspace, self.storyboard.current) {
            (Workspace::Comic, Some((scene, panel))) => format!(
                "创作进度 · 漫画 · 第 {} 幕 / 第 {} 格",
                scene + 1,
                panel + 1
            ),
            (Workspace::Comic, None) => {
                format!("创作进度 · 漫画示例 · 第 {} 格", self.selected + 1)
            }
            (workspace, _) => format!("创作进度 · {}", workspace.label()),
        };
        let existing = self.diary.input.read(cx).value();
        let next = append_marker(&existing, &marker);
        if next.chars().count() <= MAX_CHARS {
            self.diary
                .input
                .update(cx, |input, cx| input.set_value(next, window, cx));
            self.diary.notice = None;
        } else {
            self.diary.notice = Some("加入进度会超过 12000 字，正文未改动。".into());
        }
        cx.notify();
    }

    pub(crate) fn render_diary(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let diary = &self.diary;
        let day = diary.day.as_deref().unwrap_or("未打开日记");
        let body = diary.input.read(cx).value();
        let dirty = diary.dirty(cx);
        let can_save = diary.day.is_some()
            && dirty
            && !diary.conflict
            && !body.trim().is_empty()
            && body.chars().count() <= MAX_CHARS;
        let today = diary.today.as_deref();
        let wide = width >= 620.;
        let rail = div()
            .id("yuntuan-diary-days")
            .flex_shrink_0()
            .overflow_y_scroll()
            .when(wide, |el| el.w(px(154.)).max_h(px(400.)))
            .when(!wide, |el| el.w_full().max_h(px(108.)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap_1()
                    .when(wide, |el| el.flex_col())
                    .when(!wide, |el| el.flex_wrap())
                    .child(
                        Button::new("diary-today")
                            .small()
                            .ghost()
                            .label("今天")
                            .tab_stop(true)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.diary.select(None, window, cx)
                            })),
                    )
                    .children(diary.days.iter().enumerate().map(|(i, date)| {
                        let target = date.clone();
                        Button::new(("diary-day", i))
                            .small()
                            .ghost()
                            .selected(date == day)
                            .label(date.clone())
                            .tab_stop(true)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.diary.select(Some(target.clone()), window, cx)
                            }))
                    })),
            );
        let editor = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(day.to_owned()),
            )
            .when(diary.day.is_some(), |page| {
                page.child(div().w_full().child(Input::new(&diary.input).w_full()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("save-yuntuan-diary")
                                    .small()
                                    .primary()
                                    .label("保存")
                                    .disabled(!can_save)
                                    .on_click(cx.listener(|this, _, _, cx| this.diary.save(cx))),
                            )
                            .when(today == Some(day), |bar| {
                                bar.child(
                                    Button::new("insert-diary-progress")
                                        .small()
                                        .ghost()
                                        .label("记下创作进度")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.insert_diary_marker(window, cx)
                                        })),
                                )
                            })
                            .when(dirty || diary.conflict, |bar| {
                                bar.child(
                                    Button::new("reset-yuntuan-draft")
                                        .small()
                                        .ghost()
                                        .label(if diary.confirm_reset {
                                            "确认还原"
                                        } else {
                                            "还原草稿"
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.diary.reset(window, cx)
                                        })),
                                )
                            })
                            .when(dirty, |bar| {
                                bar.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::MUTED))
                                        .child("未保存"),
                                )
                            }),
                    )
            })
            .children(diary.notice.iter().map(|s| {
                div()
                    .text_sm()
                    .text_color(rgb(theme::MUTED))
                    .child(s.clone())
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::SURFACE))
            .text_color(rgb(theme::TEXT))
            .child(
                div()
                    .min_h(px(48.))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .child(
                        Button::new("close-yuntuan-diary")
                            .small()
                            .ghost()
                            .icon(IconName::ChevronLeft)
                            .label("返回工作台")
                            .tab_stop(true)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diary.open = false;
                                this.diary.clear_reset_confirmation();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("云团日记"),
                    ),
            )
            .child(
                div()
                    .id("yuntuan-diary-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(
                        div().w_full().flex().justify_center().p_3().child(
                            div()
                                .w_full()
                                .max_w(px(800.))
                                .flex()
                                .gap_3()
                                .when(!wide, |el| el.flex_col())
                                .child(rail)
                                .child(editor),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_marker_keeps_existing_text_and_line_breaks() {
        assert_eq!(append_marker("原稿  ", "下一格"), "原稿  \n下一格");
        assert_eq!(append_marker("原稿\n", "下一格"), "原稿\n下一格");
        assert_eq!(append_marker("", "下一格"), "下一格");
    }
}
