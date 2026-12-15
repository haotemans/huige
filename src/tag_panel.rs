use crate::{NOVELAI_MODEL, Studio, theme};
use gpui::{
    App, Context, Div, Entity, EntityInputHandler as _, SharedString, Task, Window, div,
    prelude::*, px, rgb,
};
use gpui_component::{
    Sizable, StyledExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    input::{Input, InputState},
};
use huige_core::tags::{
    PromptFormat, Tag, TagCatalog, TagCategory, TagOperation, TagQuery, TagResponse,
    append_to_prompt,
};
use huige_core::{
    agent::AgentTools,
    artist_presets::{ArtistPreset, Version},
};
use std::time::Duration;

#[derive(Clone, Copy, Default, PartialEq)]
enum LabelLanguage {
    #[default]
    Original,
    Chinese,
}

impl LabelLanguage {
    fn label<'a>(self, original: &'a str, translation: Option<&'a str>) -> &'a str {
        match self {
            Self::Original => original,
            Self::Chinese => translation.unwrap_or(original),
        }
    }
}

pub struct TagPicker {
    pub input: Entity<InputState>,
    weight: Entity<InputState>,
    pub presets: Option<Version>,
    category: Option<TagCategory>,
    negative: bool,
    language: LabelLanguage,
    results: Vec<Tag>,
    message: Option<SharedString>,
    search: Option<Task<()>>,
}

impl TagPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        Self {
            input: cx.new(|cx| InputState::new(window, cx).placeholder("搜索中文、原名或别名")),
            weight: cx.new(|cx| InputState::new(window, cx).placeholder("权重（可选）")),
            presets: None,
            category: None,
            negative: false,
            language: LabelLanguage::default(),
            results: Vec::new(),
            message: None,
            search: None,
        }
    }
}

impl Studio {
    pub fn search_tags(&mut self, cx: &mut Context<Self>) {
        let text = self.tags.input.read(cx).value().to_string();
        let category = self.tags.category;
        self.tags.search = None;
        self.tags.results.clear();
        if self.tags.presets.is_some() {
            self.tags.message = None;
            cx.notify();
            return;
        }
        self.tags.message = (!text.trim().is_empty()).then(|| "正在搜索…".into());
        cx.notify();
        if text.trim().is_empty() {
            return;
        }

        let executor = cx.background_executor().clone();
        self.tags.search = Some(cx.spawn(async move |this, cx| {
            executor.timer(Duration::from_millis(150)).await;
            let result = executor
                .spawn(async move {
                    let catalog = TagCatalog::with_bundled(&TagCatalog::default_path()?)?;
                    catalog.query(TagQuery {
                        operation: TagOperation::Search,
                        text: &text,
                        category,
                        limit: 8,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tags.message = None;
                match result {
                    Ok(TagResponse::Tags(tags)) if tags.is_empty() => {
                        this.tags.message = Some("没有匹配标签".into());
                    }
                    Ok(TagResponse::Tags(tags)) => this.tags.results = tags,
                    Ok(_) => unreachable!("search returns tags"),
                    Err(error) => this.tags.message = Some(format!("标签搜索失败：{error}").into()),
                }
                cx.notify();
            });
        }));
    }

    pub fn insert_first_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tag) = self.tags.results.first().cloned() {
            self.insert_tag(&tag, window, cx);
        }
    }

    fn insert_preset(
        &mut self,
        preset: &ArtistPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tag_prompt_format(cx) != PromptFormat::NovelAi
            || self.tags.presets != Some(preset.version)
        {
            return;
        }
        let current = self.prompt.read(cx).value();
        self.tags.message = Some(if let Some(prefix) = preset.prefix(&current) {
            self.prompt.update(cx, |input, cx| {
                input.replace_text_in_range(Some(0..0), &prefix, window, cx)
            });
            "已加入正向提示词".into()
        } else {
            "正向提示词已包含这组画师".into()
        });
        cx.notify();
    }

    fn insert_tag(&mut self, tag: &Tag, window: &mut Window, cx: &mut Context<Self>) {
        let format = self.tag_prompt_format(cx);
        let weight_input = self.tags.weight.read(cx).value();
        let value = weight_input.trim();
        let weight = if format == PromptFormat::NovelAi && !value.is_empty() {
            match value.parse() {
                Ok(weight) => Some(weight),
                Err(_) => {
                    self.tags.message = Some("请输入有效的数字权重".into());
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let artist_first = tag.category == TagCategory::Artist
            && format == PromptFormat::NovelAi
            && !self.tags.negative;
        match tag.prompt(format, weight) {
            Ok(tag) => {
                let target = if self.tags.negative {
                    &self.negative
                } else {
                    &self.prompt
                };
                let existing = target.read(cx).value();
                if artist_first && !existing.trim().is_empty() {
                    let prefix = format!("{tag}, ");
                    target.update(cx, |input, cx| {
                        input.replace_text_in_range(Some(0..0), &prefix, window, cx)
                    });
                } else {
                    let text = append_to_prompt(existing.as_ref(), &tag);
                    target.update(cx, |input, cx| input.set_value(text, window, cx));
                }
                let target_label = if self.tags.negative {
                    "负向"
                } else {
                    "正向"
                };
                self.tags.message = Some(format!("已加入{target_label}提示词").into());
            }
            Err(error) => self.tags.message = Some(error.to_string().into()),
        }
        cx.notify();
    }

    pub(crate) fn tag_prompt_format(&self, cx: &App) -> PromptFormat {
        if self.model.read(cx).selected_value() == Some(&NOVELAI_MODEL) {
            PromptFormat::NovelAi
        } else {
            PromptFormat::Danbooru
        }
    }

    pub fn tag_picker(&self, cx: &mut Context<Self>) -> Div {
        let selected = ButtonCustomVariant::new(cx)
            .color(rgb(theme::SELECTED).into())
            .foreground(rgb(theme::ACCENT).into())
            .hover(rgb(theme::SELECTED).into())
            .active(rgb(theme::SELECTED).into());
        let mut header = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .font_semibold()
            .child("标签词库");
        if self.tag_prompt_format(cx) == PromptFormat::NovelAi {
            for (index, (version, label)) in
                [(Version::V5, "画师串 5"), (Version::V45, "画师串 4.5")]
                    .into_iter()
                    .enumerate()
            {
                let active = self.tags.presets == Some(version);
                let button = Button::new(("preset-version", index)).small().label(label);
                header = header.child(
                    (if active {
                        button.custom(selected)
                    } else {
                        button.ghost()
                    })
                    .tooltip(if active {
                        "返回标签搜索"
                    } else {
                        "浏览内置画师串"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tags.presets = (!active).then_some(version);
                        this.search_tags(cx);
                    })),
                );
            }
        }
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_shrink_0()
            .p_3()
            .rounded(px(12.))
            .border_1()
            .border_color(gpui::rgba(theme::GLASS_HAIRLINE))
            .bg(gpui::rgba(theme::GLASS_CARD))
            .shadow(theme::card_shadow())
            .text_sm()
            .child(header)
            .child(Input::new(&self.tags.input).small());
        if let Some(version) = self.tags.presets {
            let matches = AgentTools::artist_presets(version, &self.tags.input.read(cx).value());
            let hint = format!("{} 组 · 点击加入正向提示词", matches.len());
            return panel
                .child(div().text_xs().text_color(rgb(theme::MUTED)).child(hint))
                .child(
                    div()
                        .id("artist-presets")
                        .max_h(px(164.))
                        .overflow_y_scroll()
                        .children(matches.into_iter().enumerate().map(|(i, preset)| {
                            let names = preset
                                .prompt
                                .split(", ")
                                .filter_map(|part| {
                                    part.split_once("artist:")
                                        .map(|(_, name)| name.trim_end_matches(" ::"))
                                })
                                .collect::<Vec<_>>();
                            let label = format!("{} 人  ·  {}", names.len(), names.join(" / "));
                            div()
                                .id(("artist-preset", i))
                                .w_full()
                                .px_1()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .truncate()
                                .hover(|row| row.bg(rgb(theme::SELECTED)))
                                .child(label)
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(preset.prompt.clone())
                                        .build(window, cx)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.insert_preset(preset, window, cx)
                                }))
                        })),
                )
                .children(self.tags.message.clone());
        }
        let categories = [
            None,
            Some(TagCategory::Artist),
            Some(TagCategory::Character),
            Some(TagCategory::General),
        ];
        let filters = categories.into_iter().enumerate().map(|(index, category)| {
            let active = self.tags.category == category;
            let button = Button::new(("tag-category", index))
                .compact()
                .small()
                .label(category.map_or("全部", TagCategory::label));
            (if active {
                button.custom(selected)
            } else {
                button.ghost()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.tags.category != category {
                    this.tags.category = category;
                    this.search_tags(cx);
                }
            }))
        });

        let targets = [(false, "正向"), (true, "负向")]
            .into_iter()
            .enumerate()
            .map(|(index, (negative, label))| {
                let button = Button::new(("tag-target", index)).small().label(label);
                let active = self.tags.negative == negative;
                (if active {
                    button.custom(selected)
                } else {
                    button.ghost()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tags.negative = negative;
                    cx.notify();
                }))
            });

        let format = self.tag_prompt_format(cx);
        let chip_style = ButtonCustomVariant::new(cx)
            .color(rgb(theme::SURFACE).into())
            .foreground(rgb(theme::TEXT).into())
            .border(rgb(theme::BORDER).into())
            .hover(rgb(theme::SELECTED).into())
            .active(rgb(theme::SELECTED).into());
        let results = self
            .tags
            .results
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, tag)| {
                let label = match format {
                    PromptFormat::NovelAi => &tag.novelai_candidate,
                    PromptFormat::Danbooru => &tag.name,
                };
                let translation = tag
                    .translation
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && *s != label);
                let display = self.tags.language.label(label, translation);
                Button::new(("add-tag", index))
                    .custom(chip_style)
                    .small()
                    .rounded(px(12.))
                    .child(div().max_w(px(145.)).truncate().child(display.to_owned()))
                    .tooltip(match translation {
                        Some(zh) => format!("{label} · {zh}"),
                        None => format!("添加 {label}"),
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.insert_tag(&tag, window, cx)),
                    )
            });

        panel
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .children(filters)
                    .child(div().flex_1())
                    .child({
                        let chinese = self.tags.language == LabelLanguage::Chinese;
                        let button = Button::new("tag-label-language")
                            .compact()
                            .small()
                            .label("中文");
                        (if chinese {
                            button.custom(selected)
                        } else {
                            button.ghost()
                        })
                        .tooltip(if chinese {
                            "显示原标签"
                        } else {
                            "显示中文译名"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tags.language = if chinese {
                                LabelLanguage::Original
                            } else {
                                LabelLanguage::Chinese
                            };
                            cx.notify();
                        }))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .child("添加到"),
                    )
                    .children(targets)
                    .when(format == PromptFormat::NovelAi, |row| {
                        row.child(
                            div()
                                .w(px(74.))
                                .flex_shrink_0()
                                .child(Input::new(&self.tags.weight).small()),
                        )
                    }),
            )
            .when(!self.tags.results.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("tag-results-scroll")
                        .max_h(px(164.))
                        .overflow_y_scroll()
                        .child(div().flex().flex_wrap().gap_1().p_1().children(results)),
                )
            })
            .children(self.tags.message.iter().map(|message| {
                div()
                    .text_xs()
                    .text_color(rgb(theme::MUTED))
                    .child(message.clone())
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::LabelLanguage;

    #[test]
    fn tag_labels_default_to_model_tokens_and_fall_back_when_untranslated() {
        for token in ["dutch angle", "dutch_angle"] {
            assert_eq!(
                LabelLanguage::default().label(token, Some("倾斜构图")),
                token
            );
            assert_eq!(
                LabelLanguage::Chinese.label(token, Some("倾斜构图")),
                "倾斜构图"
            );
        }
        assert_eq!(LabelLanguage::Chinese.label("wlop", None), "wlop");
    }
}
