mod page;
mod workspace;
mod theme;
mod tag_cli;
mod tag_panel;
mod prompt_input;
mod artist_weights;
mod generation_settings;
mod gallery_panel;
mod gallery_cli;
mod illustration;
mod local_agent;
mod agent_prompt_writer;
mod agent_cli;
mod studio_sync;
use huige_core::sync::{Command,Origin,Store,Snapshot};
mod storyboard_ui;
mod scene_agent_ui;
mod settings_ui;

use anyhow::{Context as _, Result, bail};
use gpui::{App, Application, AssetSource, Bounds, Context, Entity, MouseButton, Point, Pixels, RenderImage, SharedString, Subscription, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions, div, img, point, prelude::*, px, rgb, rgba, size};
use gpui_component::{
    Icon, IconName, IndexPath, Root, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    input::{Input, InputEvent, InputState},
    select::{Select, SelectEvent, SelectState},
};
use huige_core::gallery::{Gallery, GalleryKind};
use image::{Frame, RgbaImage};
use std::{borrow::Cow, path::PathBuf, sync::Arc, time::{Instant, SystemTime, UNIX_EPOCH}};


const NOVELAI_MODEL: &str = "NovelAI";
const MODELS: [&str; 9] = [
    NOVELAI_MODEL, "GPT Image", "Nano Banana", "Seedream", "Anima",
    "NoobAI", "Krea 2", "MOSS", "ComfyUI",
];

struct WorkspaceAssets;

impl WorkspaceAssets {
    const ICONS: &[(&str, &[u8])] = &[
        ("icons/chevron-left.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="m15 6-6 6 6 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
        ("icons/chevron-right.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="m9 6 6 6-6 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
        ("icons/chevron-down.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="m6 9 6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
        ("icons/app-settings.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M4 6h5m4 0h7M4 12h10m4 0h2M4 18h2m4 0h10"/><circle cx="11" cy="6" r="2"/><circle cx="16" cy="12" r="2"/><circle cx="8" cy="18" r="2"/></g></svg>"#),
        ("icons/agent-chat.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M20 11.5a7 7 0 0 1-7 7H7l-4 2 1.3-4.5A7 7 0 0 1 10 4.5h3a7 7 0 0 1 7 7Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 11.5h.01m3.5 0h.01m3.5 0h.01" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>"#),
        ("icons/panel-left.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/></g></svg>"#),
        ("icons/workspace-illustration.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="9" r="1.4"/><path d="m3 17 5-4 3 2 4-5 6 6"/></g></svg>"#),
        ("icons/workspace-comic.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 12h18M12 4v16"/></g></svg>"#),
        ("icons/workspace-style.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3a9 9 0 0 0 0 18h.7a2 2 0 0 0 1.4-3.4 1.2 1.2 0 0 1 .9-2h2.4A3.6 3.6 0 0 0 21 12a9 9 0 0 0-9-9Z"/><path d="M7.5 12h.01M9.4 7.9h.01m4.2-.6h.01m3.2 2.7h.01"/></g></svg>"#),
        ("icons/workspace-assets.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="7" width="15" height="13" rx="2"/><path d="M7 4h12a2 2 0 0 1 2 2v10M3 16l4-3 3 2 3-4 5 5"/></g></svg>"#),
        ("icons/sparkle.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
    ];
}

impl AssetSource for WorkspaceAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::ICONS.iter().find(|(name, _)| *name == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(if path == "icons" {
            Self::ICONS.iter().map(|(name, _)| (*name).into()).collect()
        } else {
            Vec::new()
        })
    }
}



fn as_gpui_image(pixmap: resvg::tiny_skia::Pixmap) -> Result<Arc<RenderImage>> {
    let width = pixmap.width();
    let height = pixmap.height();
    let mut bytes = pixmap.take();
    for pixel in bytes.chunks_exact_mut(4) { pixel.swap(0, 2); }
    let image = RgbaImage::from_raw(width, height, bytes).context("图像内存大小异常")?;
    Ok(Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(image)])))
}

struct Studio {
    ui_font: SharedString,
    workspace: workspace::Workspace,
    inspector: usize,
    project_open: bool,
    storyboard: storyboard_ui::StoryboardUi,
    scene_agent: Entity<scene_agent_ui::SceneAgent>,
    agent_dock_open: bool,
    settings_open: bool,
    model: Entity<SelectState<Vec<&'static str>>>,
    generation_settings: generation_settings::GenerationSettings,
    gallery: gallery_panel::GalleryPanel,
    illustration: illustration::Illustration,
    prompt: Entity<InputState>,
    negative: Entity<InputState>,
    prompt_paste_message: Option<SharedString>,
    artist_weights: artist_weights::ArtistWeights,
    tags: tag_panel::TagPicker,
    agent_input: Entity<InputState>,
    agent_output: Entity<SharedString>,
    prompt_writer: Entity<agent_prompt_writer::PromptWriter>,
    prompt_brief: Entity<InputState>,
    last_selection: Option<Option<huige_core::sync::Selection>>,
    sync_notice: Option<SharedString>,
    last_agent_edit: [Option<huige_core::skills::DialogueEdit>; 4],
    art: Arc<RenderImage>,
    sample_thumbnails: Vec<Arc<RenderImage>>,
    renderer: Arc<page::Renderer>,
    inputs: [Entity<InputState>;4],
    _subs: Vec<Subscription>,
    selected: usize,
    zoom: f32,
    offset: Point<Pixels>,
    drag: Option<Point<Pixels>>,
    exporting: bool,
    queue_open: bool,
    export_notice: Option<SharedString>,
}

impl Studio {
    fn new(window: &mut Window, cx: &mut Context<Self>, ui_font: SharedString, renderer: Arc<page::Renderer>, art: Arc<RenderImage>, sample_thumbnails: Vec<Arc<RenderImage>>, store: Store, state: Snapshot) -> Self {
        let storyboard = storyboard_ui::StoryboardUi::new(store, state, window, cx);
        let selected = storyboard.text.selected.filter(|s|s.scene.is_none() && (1..=4).contains(&s.panel)).map_or(0, |s|s.panel-1);
        let inputs = std::array::from_fn(|i| {
            let sample = storyboard.text.dialogues.inspect(i).unwrap().text.clone(); cx.new(|cx| InputState::new(window, cx).default_value(sample)) });
        let mut subs: Vec<_> = inputs.iter().enumerate().map(|(panel, input)| {
            cx.subscribe_in(input, window, move |this, source, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = source.read(cx).value().to_string();
                    if let Err(e) = this.storyboard.apply(Command::Dialogue {panel:panel+1,text:value}, Origin::Gui) {
                        this.sync_notice = Some(e.to_string().into());
                    }
                    cx.notify();
                }
            })
        }).collect();
        let model = cx.new(|cx| SelectState::new(MODELS.to_vec(), Some(IndexPath::new(0)), window, cx));
        subs.push(cx.subscribe(&model, |this, _, _: &SelectEvent<Vec<&'static str>>, cx| {
            this.prompt_paste_message = None;
            this.artist_weights.close();
            if this.tags.presets.take().is_some() { this.search_tags(cx); }
            cx.notify();
        }));
        let generation_settings = generation_settings::GenerationSettings::new(window, cx);
        let prompt = cx.new(|cx| InputState::new(window, cx).auto_grow(1, 4).default_value(storyboard.text.positive.clone()));
        let negative = cx.new(|cx| InputState::new(window, cx).auto_grow(1, 4).default_value(storyboard.text.negative.clone()));
        for input in [&prompt,&negative] {
            subs.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) { this.publish_prompt(cx); cx.notify(); }
            }));
        }
        let tags = tag_panel::TagPicker::new(window, cx);
        subs.push(cx.subscribe_in(&tags.input, window, |this, _, event, window, cx| {
            match event {
                InputEvent::Change => this.search_tags(cx),
                InputEvent::PressEnter { .. } => this.insert_first_tag(window, cx),
                _ => {}
            }
        }));
        let agent_input = cx.new(|cx| InputState::new(window, cx)
            .auto_grow(2, 5)
            .placeholder("输入对白或提示词，再选择操作…"));
        let agent_output = cx.new(|_| SharedString::from(""));
        let prompt_writer = cx.new(|_| agent_prompt_writer::PromptWriter::default());
        let prompt_brief = cx.new(|cx| InputState::new(window, cx)
            .auto_grow(3, 7).placeholder("可插入模板，再填写标签或描述…"));
        Self::subscribe_studio(window, cx);
        let scene_agent = cx.new(|cx| scene_agent_ui::SceneAgent::new(window,cx));
        let composer = scene_agent.read(cx).task.clone();
        subs.push(cx.subscribe_in(&composer, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter {secondary:true}) {
                this.ask_scene_agent(window,cx);
            }
        }));
        subs.push(cx.observe(&scene_agent, |_, _, cx| cx.notify()));
        Self { ui_font, inspector: 0, project_open: true, storyboard, scene_agent, agent_dock_open: false, settings_open: false, model, generation_settings, gallery: gallery_panel::GalleryPanel::default(), illustration: illustration::Illustration::new(cx.focus_handle()), prompt, negative, prompt_paste_message: None, artist_weights: artist_weights::ArtistWeights::default(), tags, agent_input, agent_output, prompt_writer, prompt_brief, sync_notice: None, last_selection: None, last_agent_edit: [None, None, None, None], workspace: workspace::Workspace::Comic, art, sample_thumbnails, renderer, inputs, _subs: subs, selected, zoom: 1., offset: point(px(0.), px(0.)), drag: None,
            exporting: false, queue_open: false, export_notice: None }
    }

    fn project_rail_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("toggle-project-rail").ghost().small().icon(IconName::PanelLeft)
            .tooltip(if self.project_open { "收起创作过程" } else { "打开创作过程" })
            .on_click(cx.listener(|this, _, _, cx| {
                this.project_open = !this.project_open;
                cx.notify();
            }))
    }

    fn export(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting { return; }
        let texts: [String; 4] = std::array::from_fn(|panel| {
            self.storyboard.text.dialogues.inspect(panel).map(|dialogue| dialogue.text.clone()).unwrap_or_default()
        });
        let renderer = self.renderer.clone();
        self.exporting = true;
        self.export_notice = Some("正在导出 4K PNG…".into());
        cx.notify();
        let job = cx.background_spawn(async move {
            let start = Instant::now();
            let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
            let directory = match huige_core::storage::LocalStore::portable_root() {
                Some(root) => {
                    let dir = root.join("exports");
                    std::fs::create_dir_all(&dir)?;
                    dir
                },
                None => std::env::current_dir()?,
            };
            let output = directory.join(format!("huige-demo-{timestamp}.png"));
            renderer.export(texts.each_ref().map(String::as_str), &output)?;
            let archive = Gallery::local().and_then(|gallery| gallery.import(GalleryKind::Output, &output));
            Ok::<_, anyhow::Error>((output, start.elapsed().as_millis(), archive))
        });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |this, cx| {
                this.exporting = false;
                this.export_notice = Some(match outcome {
                    Ok((path, ms, Ok(_))) => {
                        this.refresh_output_gallery(cx);
                        if this.workspace == workspace::Workspace::Illustration {
                            this.refresh_illustration_recent(cx);
                        }
                        format!("已导出 {} · 已存入图库 · {ms} ms", path.display()).into()
                    },
                    Ok((path, _, Err(error))) => format!("已导出 {} · 图库存档失败：{error}", path.display()).into(),
                    Err(error) => format!("导出失败：{error}").into(),
                });
                cx.notify();
            });
        }).detach();
    }
}

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        if self.settings_open {
            return self.render_settings(vw, cx).into_any_element();
        }
        let vh: f32 = viewport.height.into();
        let layout = self.workspace.layout(vw, self.project_open, self.agent_dock_open);
        let available_w = (layout.center_width - 48.).max(80.);
        let available_h = page::comic_height(vh, vw, self.queue_open);
        let fit = (available_w / 768.).min(available_h / 1024.);
        let scale = self.zoom * fit;
        let mut sheet = div().relative().flex_shrink_0().w(px(768. * scale)).h(px(1024. * scale))
            .rounded(px(12.)).overflow_hidden().shadow(theme::artwork_shadow())
            .child(img(self.art.clone()).size_full());
        for (panel, (x,y)) in page::BUBBLES.into_iter().enumerate() {
            let Ok(dialogue) = self.storyboard.text.dialogues.inspect(panel) else { continue };
            let lines = page::lines(&dialogue.text);
            if lines.is_empty() { continue; }
            sheet = sheet.child(div().absolute()
                .left(px(x * scale)).top(px(y * scale)).w(px(270. * scale)).h(px(80. * scale))
                .rounded(px(20. * scale)).border(px(2. * scale)).border_color(rgb(0x283940))
                .bg(rgb(0xfffaf0)).text_color(rgb(0x17272e)).font_family(self.renderer.font().to_owned())
                .text_size(px(21. * scale)).line_height(px(25. * scale))
                .flex().flex_col().items_center().justify_center()
                .children(lines.into_iter().map(|line| div().child(line))));
        }
        let canvas = div().id("canvas").relative().flex_1().h_full().overflow_hidden().bg(rgba(theme::GLASS_CANVAS))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, _| { this.drag = Some(e.position); }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &gpui::MouseUpEvent, _, _| { this.drag = None; }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if !e.dragging() { this.drag = None; return; }
                if let Some(prev) = this.drag.replace(e.position) {
                    this.offset = this.offset + e.position - prev;
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, e: &gpui::ScrollWheelEvent, _, cx| {
                let delta: f32 = e.delta.pixel_delta(px(20.)).y.into();
                this.zoom = (this.zoom * (delta * 0.008).exp()).clamp(0.42, 2.8);
                cx.notify();
            }))
            .child(div().absolute().left(px((available_w + 48. - 768. * scale) / 2.) + self.offset.x).top(px(16.) + self.offset.y).child(sheet));
        let tab_style = ButtonCustomVariant::new(cx)
            .color(rgba(0x00000000).into())
            .foreground(rgb(theme::MUTED).into())
            .hover(rgba(theme::GLASS_TRACK).into());
        let active_tab_style = tab_style
            .color(rgb(theme::SELECTED).into())
            .foreground(rgb(theme::ACCENT_TEXT).into())
            .hover(rgb(theme::SELECTED).into());
        let tabs = workspace::Workspace::ALL.into_iter().enumerate().map(|(index, mode)| {
            Button::new(("workspace", index))
                .small().h(px(32.)).px_2().rounded(px(8.))
                .icon(Icon::empty().path(mode.icon_path()))
                .label(mode.label())
                .custom(if self.workspace == mode { active_tab_style } else { tab_style })
                .tooltip(mode.label())
                .tab_stop(true)
                .on_click(cx.listener(move |this, _, _, cx| this.switch_workspace(mode, cx)))
        }).collect::<Vec<_>>();
        let comic = self.workspace == workspace::Workspace::Comic;
        let illustration = self.workspace == workspace::Workspace::Illustration;
        let story_panel = self.storyboard.current;
        let canvas_title = match story_panel {
            Some((scene,panel)) if comic => format!("第 {:02} 幕 · 分镜 {:02}",scene+1,panel+1),
            _ if comic => "末班车".into(),
            _ => "画布".into(),
        };
        let center = if comic && story_panel.is_some() { self.storyboard_preview(available_w,available_h).into_any_element() }
        else if comic { canvas.into_any_element() } else if illustration {
            self.illustration_canvas(available_w + 48., cx).into_any_element()
        } else {
            div().flex_1().h_full().bg(rgba(theme::GLASS_CANVAS)).flex().flex_col().items_center().justify_center().p_6()
                .child(
                    div().max_w(px(320.)).w_full().p_6().rounded(px(16.)).bg(rgba(theme::GLASS_CARD))
                        .border_1().border_color(rgba(theme::GLASS_SPECULAR)).shadow(theme::card_shadow())
                        .flex().flex_col().items_center().gap_3()
                        .child(
                            div().w(px(44.)).h(px(44.)).rounded(px(14.)).bg(rgb(theme::SELECTED))
                                .text_color(rgb(theme::ACCENT)).flex().items_center().justify_center()
                                .child(Icon::empty().path("icons/workspace-style.svg"))
                        )
                        .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child("风格实验室"))
                        .child(div().text_xs().text_color(rgb(theme::MUTED)).child("整理画师组合、色板与参考样张，形成可复用的画风预设。"))
                )
                .into_any_element()
        };
        let inspector_tabs = ["生成", "属性"].into_iter().enumerate().map(|(i, label)| {
            let active = self.inspector == i;
            let mut item = div().id(("inspector", i)).flex_1().py_1().rounded(px(8.))
                .flex().items_center().justify_center().text_xs().cursor_pointer()
                .text_color(rgb(if active { theme::TEXT } else { theme::MUTED }))
                .font_weight(if active { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::MEDIUM })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| { this.inspector = i; cx.notify(); }));
            if active {
                item = item.bg(rgb(theme::SURFACE)).shadow(theme::card_shadow());
            }
            item
        }).collect::<Vec<_>>();
        let artist_weights = self.artist_weight_panel(cx);
        let model_card = div().flex().flex_col().gap_2().p_3().rounded(px(12.))
            .bg(rgba(theme::GLASS_CARD)).border_1().border_color(rgba(theme::GLASS_HAIRLINE)).shadow(theme::card_shadow())
            .child(div().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(theme::MUTED)).child("模型与参数"))
            .child(Select::new(&self.model).w_full())
            .when(self.model.read(cx).selected_value() == Some(&NOVELAI_MODEL), |panel| {
                panel.child(self.generation_settings.panel(cx))
            });
        let prompt_card = div().flex().flex_col().gap_2().p_3().rounded(px(12.))
            .bg(rgba(theme::GLASS_CARD)).border_1().border_color(rgba(theme::GLASS_HAIRLINE)).shadow(theme::card_shadow())
            .child(div().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(theme::MUTED)).child("正向提示词"))
            .child(self.prompt_input(&self.prompt, cx))
            .children(artist_weights)
            .child(div().pt_1().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(theme::MUTED)).child("负向提示词"))
            .child(self.prompt_input(&self.negative, cx))
            .children(self.prompt_paste_message.iter().map(|message| {
                div().text_xs().text_color(rgb(theme::MUTED)).child(message.clone())
            }));
        let generation = div().flex().flex_col().gap_3()
            .child(model_card)
            .child(prompt_card)
            .child(self.tag_picker(cx));
        let dialog_layer = Root::render_dialog_layer(window, cx);
        let floating_canvas_bar = if comic && story_panel.is_none() {
            Some(
                div().px_3().py_1().rounded_full().bg(rgba(theme::GLASS_PILL))
                    .border_1().border_color(rgba(theme::GLASS_SPECULAR)).shadow(theme::pill_shadow())
                    .flex().items_center().gap_2()
                    .child(Button::new("zoom-out").ghost().small().label("−").on_click(cx.listener(|this,_,_,cx| { this.zoom=(this.zoom/1.15).max(0.42); cx.notify(); })))
                    .child(div().text_xs().font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(theme::TEXT)).child(format!("{}%", (self.zoom*100.).round() as i32)))
                    .child(Button::new("zoom-in").ghost().small().label("+").on_click(cx.listener(|this,_,_,cx| { this.zoom=(this.zoom*1.15).min(2.8); cx.notify(); })))
                    .child(div().w(px(1.)).h(px(14.)).bg(rgba(theme::GLASS_HAIRLINE)))
                    .child(Button::new("fit-canvas").ghost().small().label("适应窗口").tooltip("恢复画布的初始缩放和位置").on_click(cx.listener(|this,_,_,cx| {
                        this.zoom=1.; this.offset=point(px(0.),px(0.)); cx.notify();
                    })))
                    .child(Button::new("export").primary().small().label("导出 4K PNG").on_click(cx.listener(|this, _, window, cx| this.export(window,cx))))
            )
        } else if illustration && self.illustration.item.is_some() {
            Some(
                div().px_3().py_1().rounded_full().bg(rgba(theme::GLASS_PILL))
                    .border_1().border_color(rgba(theme::GLASS_SPECULAR)).shadow(theme::pill_shadow())
                    .flex().items_center().gap_2()
                    .child(self.illustration_toolbar(cx))
            )
        } else {
            None
        };
        let toolbar = div().flex().items_center().gap_1()
            .child(Button::new("open-agent-chat")
                .small().h(px(32.)).px_2().rounded(px(8.))
                .icon(Icon::empty().path("icons/agent-chat.svg"))
                .label("创作助手")
                .custom(if self.agent_dock_open || self.scene_agent.read(cx).has_activity() { active_tab_style } else { tab_style })
                .tooltip(self.scene_agent.read(cx).toolbar_hint()).tab_stop(true)
                .on_click(cx.listener(|this, _, _, cx| { this.agent_dock_open = !this.agent_dock_open; cx.notify(); })))
            .child(self.settings_button(cx));
        let agent_scene = if comic { story_panel.map(|(scene, _)| scene) } else { None };
        let right_panel = match layout.panel {
            workspace::RightPanel::Inspector => Some(
                div().flex_shrink_0().w(px(layout.right_width)).h_full().flex().flex_col()
                    .bg(rgba(theme::GLASS_SIDEBAR)).border_l_1().border_color(rgba(theme::GLASS_HAIRLINE))
                    .child(
                        div().px_3().pt_3().pb_2().flex_shrink_0().child(
                            div().flex().gap_1().p(px(3.)).rounded(px(10.)).bg(rgba(theme::GLASS_TRACK)).children(inspector_tabs)
                        )
                    )
                    .child(
                        div().id("inspector-scroll").flex_1().min_h_0().overflow_y_scroll().px_3().pb_3().flex().flex_col().gap_3()
                            .when(self.inspector == 0, |panel| panel.child(generation))
                            .when(self.inspector == 1 && illustration, |panel| panel.child(self.illustration_properties()))
                            .when(self.inspector == 1 && comic && story_panel.is_some(), |panel| panel.child(self.storyboard_properties(cx)))
                            .when(self.inspector == 1 && comic && story_panel.is_none(), |panel| panel
                                .child(
                                    div().p_3().rounded(px(12.)).bg(rgba(theme::GLASS_CARD))
                                        .border_1().border_color(rgba(theme::GLASS_HAIRLINE)).shadow(theme::card_shadow())
                                        .flex().flex_col().gap_2()
                                        .child(div().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(theme::MUTED)).child(format!("第 {} 格 · 对白",self.selected+1)))
                                        .child(Input::new(&self.inputs[self.selected]))
                                        .child(div().text_xs().text_color(rgb(theme::MUTED)).child("滚轮缩放 · 按住左键拖动画布 · 最多 20 字"))
                                ))
                            .when(self.inspector == 1 && !comic && !illustration, |panel| panel.child(div().text_sm().text_color(rgb(theme::MUTED)).child("暂无可编辑对象")))
                    )
                    .when(self.inspector == 0, |panel| {
                        panel.child(
                            div().p_3().flex_shrink_0().border_t_1().border_color(rgba(theme::GLASS_HAIRLINE)).bg(rgba(theme::GLASS_BAR))
                                .child(
                                    div().w_full().py_2().px_3().rounded(px(10.)).bg(rgb(theme::SELECTED))
                                        .text_color(rgb(theme::ACCENT_TEXT))
                                        .flex().items_center().justify_center().gap_2().text_sm().font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(Icon::empty().path("icons/sparkle.svg"))
                                        .child("生成图像 · 后端未连接")
                                )
                        )
                    })
                    .into_any_element(),
            ),
            workspace::RightPanel::Agent => Some(
                self.render_agent_dock(agent_scene, illustration, layout.right_width, cx).into_any_element(),
            ),
            workspace::RightPanel::None => None,
        };
        div().size_full().font_family(self.ui_font.clone()).flex().flex_col().bg(rgba(theme::GLASS_WINDOW)).text_color(rgb(theme::TEXT))
            .child(div().min_h(px(50.)).flex_shrink_0().px_3().flex_wrap().flex().items_center().justify_between().bg(rgba(theme::GLASS_BAR)).border_b_1().border_color(rgba(theme::GLASS_HAIRLINE))
                .child(div().flex().flex_wrap().items_center().gap_1().children(tabs))
                .when(comic, |bar| bar.child(
                    div().flex().items_center().gap_2().min_w_0()
                        .child(self.project_rail_button(cx))
                        .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_ellipsis().child(canvas_title))
                ))
                .child(toolbar))
            .children(self.sync_notice.iter().map(|msg| div().px_2().text_sm().child(msg.clone())))
            .child(div().flex().flex_1().min_h_0().w_full().overflow_hidden()
            .child(div().flex().flex_col().flex_1().min_w_0().h_full()
            .when(self.workspace == workspace::Workspace::Assets, |root| {
                root.child(div().flex_1().min_h_0().w_full().child(self.gallery_panel(layout.center_width, cx)))
            })
            .when(self.workspace != workspace::Workspace::Assets, |root| root
              .child(div().flex().flex_1().min_h(px(0.)).overflow_hidden().w_full()
                .when(layout.left_width > 0., |body| body.child(
                    div().id("project-scroll").w(px(layout.left_width)).flex_shrink_0().h_full().overflow_y_scroll().p_3().flex().flex_col().gap_2()
                        .bg(rgba(theme::GLASS_SIDEBAR)).border_r_1().border_color(rgba(theme::GLASS_HAIRLINE))
                        .child(self.storyboard_rail(cx))
                ))
                .child(div().flex_1().min_w(px(0.)).h_full().flex().flex_col().overflow_hidden()
                    .child(
                        div().relative().flex_1().min_h(px(0.)).overflow_hidden()
                            .child(center)
                            .children(floating_canvas_bar.map(|bar| {
                                div().absolute()
                                    // Illustration already owns a bottom history strip.
                                    .when(illustration, |rail| rail.top(px(14.)))
                                    .when(!illustration, |rail| rail.bottom(px(14.)))
                                    .left_0().right_0().flex().justify_center().child(bar)
                            }))
                    )
                    .when(!illustration, |body| body.child(
                        div().flex_shrink_0().border_t_1().border_color(rgb(theme::BORDER)).p_2()
                        .child(div().flex().items_center().gap_2()
                            .child(Button::new("queue-toggle").label(if self.queue_open { "收起任务队列" } else { "展开任务队列" }).on_click(cx.listener(|this, _, _, cx| { this.queue_open = !this.queue_open; cx.notify(); })))
                            .when(comic, |row| row.children(self.export_notice.iter().map(|message| {
                                use gpui_component::tooltip::Tooltip;
                                let tooltip = message.clone();
                                div().id("export-notice").flex_1().min_w_0().text_sm().text_color(rgb(theme::MUTED))
                                    .text_ellipsis().child(message.clone())
                                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                            }))))
                        .when(self.queue_open, |panel| panel.child(div().id("queue-scroll").h(px(80.)).overflow_y_scroll().text_sm().text_color(rgb(theme::MUTED)).child("暂无生成任务"))))))
            )))
            .children(right_panel))
            .children(dialog_layer)
            .into_any_element()
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    if let Some(flag) = args.next() {
        if flag == "--data-dir" {
            if args.next().is_some() { bail!("--data-dir 不接受参数"); }
            let dir = huige_core::storage::LocalStore::default_root().context("找不到本地数据目录")?;
            println!("{}", dir.display());
            return Ok(());
        }
        if flag == "tag" { return tag_cli::run(args); }
        if flag == "gallery" { return gallery_cli::run(args); }
        if flag == "agent" { return agent_cli::run(args); }
        if flag != "--export-demo" { bail!("用法: huige [--data-dir | --export-demo <path.png> | tag <command> | gallery <command> | agent <command>]"); }
        let path = PathBuf::from(args.next().context("请指定输出文件")?);
        let start = Instant::now();
        page::Renderer::new().export(page::SAMPLE, &path)?;
        println!("{}x{} PNG: {} ({} ms)", page::WIDTH, page::HEIGHT, path.display(), start.elapsed().as_millis());
        return Ok(());
    }
    let store = Store::local()?;
    let state = store.snapshot()?;
    let renderer = Arc::new(page::Renderer::new());
    let page_art = renderer.render(page::RAW_PAGE)?;
    let sample_thumbnails = (0..4)
        .map(|panel| page::sample_thumbnail(&page_art, panel).context("分镜预览生成失败").and_then(as_gpui_image))
        .collect::<Result<Vec<_>>>()?;
    let art = as_gpui_image(page_art)?;
    Application::new().with_assets(WorkspaceAssets).run(move |cx: &mut App| {
        gpui_component::init(cx);
        let ui_font = theme::apply_apple_glass_theme(cx);
        let bounds = Bounds::centered(None, size(px(1180.), px(740.)), cx);
        cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_background: WindowBackgroundAppearance::Blurred,
            ..WindowOptions::default()
        }, |window, cx| {
            let view = cx.new(|cx| Studio::new(window, cx, ui_font.clone(), renderer, art, sample_thumbnails, store, state));
            cx.new(|cx| Root::new(view, window, cx))
        }).expect("无法打开绘格窗口");
        cx.activate(true);
    });
    Ok(())
}
