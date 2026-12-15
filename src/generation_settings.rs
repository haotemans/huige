use crate::theme;
use gpui::{
    Context, Div, Entity, SharedString, Subscription, Window, div, prelude::*, px, relative, rgb,
};
use gpui_component::{
    IndexPath, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    input::{Input, InputState},
    select::{Select, SelectItem, SelectState},
    slider::{Slider, SliderEvent, SliderState},
};
use huige_core::generation_settings::{
    NOVELAI_CFG_DEFAULT, NOVELAI_CFG_MAX, NOVELAI_CFG_MIN, NOVELAI_CFG_STEP, NOVELAI_STEPS_DEFAULT,
    NOVELAI_STEPS_MAX, NOVELAI_STEPS_MIN, NovelAiResolution, NovelAiSampler,
};
use huige_core::image_parameters::NovelAiImageParameters;

use crate::Studio;

#[derive(Clone, Copy)]
struct SamplerItem(NovelAiSampler);

impl SelectItem for SamplerItem {
    type Value = NovelAiSampler;

    fn title(&self) -> SharedString {
        self.0.label().into()
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

pub struct GenerationSettings {
    cfg: Entity<SliderState>,
    steps: Entity<SliderState>,
    sampler: Entity<SelectState<Vec<SamplerItem>>>,
    dimensions: (u32, u32),
    seed: Entity<InputState>,
    _slider_subscriptions: [Subscription; 2],
}

impl GenerationSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        let cfg = cx.new(|_| {
            SliderState::new()
                .min(NOVELAI_CFG_MIN)
                .max(NOVELAI_CFG_MAX)
                .step(NOVELAI_CFG_STEP)
                .default_value(NOVELAI_CFG_DEFAULT)
        });
        let steps = cx.new(|_| {
            SliderState::new()
                .min(NOVELAI_STEPS_MIN as f32)
                .max(NOVELAI_STEPS_MAX as f32)
                .step(1.0)
                .default_value(NOVELAI_STEPS_DEFAULT as f32)
        });
        let sampler = cx.new(|cx| {
            SelectState::new(
                NovelAiSampler::ALL
                    .into_iter()
                    .map(SamplerItem)
                    .collect::<Vec<_>>(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let slider_subscriptions = [&cfg, &steps]
            .map(|slider| cx.subscribe(slider, |_, _, _: &SliderEvent, cx| cx.notify()));
        let seed = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("随机")
                .validate(|text, _| {
                    text.is_empty()
                        || (text.bytes().all(|byte| byte.is_ascii_digit())
                            && text.parse::<u64>().is_ok())
                })
        });
        Self {
            cfg,
            steps,
            sampler,
            dimensions: NovelAiResolution::Portrait.dimensions(),
            seed,
            _slider_subscriptions: slider_subscriptions,
        }
    }

    pub fn apply_image_parameters(
        &mut self,
        parameters: &NovelAiImageParameters,
        window: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        self.cfg.update(cx, |slider, cx| {
            slider.set_value(parameters.cfg, window, cx)
        });
        self.steps.update(cx, |slider, cx| {
            slider.set_value(parameters.steps as f32, window, cx)
        });
        self.sampler.update(cx, |sampler, cx| {
            sampler.set_selected_value(&parameters.sampler, window, cx);
        });
        self.dimensions = (parameters.width, parameters.height);
        self.seed.update(cx, |seed, cx| {
            seed.set_value(parameters.seed.to_string(), window, cx)
        });
    }

    pub fn panel(&self, cx: &mut Context<Studio>) -> Div {
        let value = self.cfg.read(cx).value().start();
        let preset_style = ButtonCustomVariant::new(cx)
            .color(gpui::rgba(theme::GLASS_CARD).into())
            .foreground(rgb(theme::TEXT).into())
            .border(gpui::rgba(theme::GLASS_HAIRLINE).into())
            .hover(rgb(theme::SELECTED).into());
        let selected_style = preset_style
            .color(rgb(theme::SELECTED).into())
            .foreground(rgb(theme::ACCENT_TEXT).into())
            .border(rgb(theme::ACCENT).into());
        let presets = NovelAiResolution::ALL
            .into_iter()
            .enumerate()
            .map(|(index, resolution)| {
                let (width, height) = resolution.dimensions();
                let (shape_width, shape_height, label) = match resolution {
                    NovelAiResolution::Portrait => (14., 21., "竖图"),
                    NovelAiResolution::Square => (18., 18., "方图"),
                    NovelAiResolution::Landscape => (21., 14., "横图"),
                };
                let (style, outline) = if self.dimensions == (width, height) {
                    (selected_style, theme::ACCENT)
                } else {
                    (preset_style, theme::MUTED)
                };
                Button::new(("resolution-preset", index))
                    .small()
                    .custom(style)
                    .flex_1()
                    .min_w_0()
                    .h(px(52.))
                    .rounded(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .child(
                                div()
                                    .w(px(shape_width))
                                    .h(px(shape_height))
                                    .rounded(px(3.))
                                    .border_2()
                                    .border_color(rgb(outline)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label),
                            ),
                    )
                    .tooltip(format!("{label} · {width} × {height}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.generation_settings.dimensions = resolution.dimensions();
                        cx.notify();
                    }))
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .my_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .child("CFG"),
                    )
                    .child(
                        Slider::new(&self.cfg)
                            .min_w(px(20.))
                            .bg(rgb(theme::ACCENT))
                            .text_color(rgb(theme::SURFACE)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(23.))
                            .text_right()
                            .text_xs()
                            .text_color(rgb(theme::ACCENT))
                            .child(format!("{value:.1}")),
                    )
                    .child(
                        div()
                            .w(relative(0.53))
                            .max_w(px(158.))
                            .min_w_0()
                            .flex_shrink_0()
                            .child(
                                Select::new(&self.sampler)
                                    .small()
                                    .w_full()
                                    .menu_width(px(180.)),
                            ),
                    ),
            )
            .child(div().flex().gap_2().children(presets))
            .when(
                !NovelAiResolution::ALL
                    .iter()
                    .any(|preset| preset.dimensions() == self.dimensions),
                |panel| {
                    let (width, height) = self.dimensions;
                    panel.child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .child(format!("{width} × {height}")),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(theme::MUTED)).child("步数"))
                    .child(
                        Slider::new(&self.steps)
                            .bg(rgb(theme::ACCENT))
                            .text_color(rgb(theme::SURFACE)),
                    )
                    .child(
                        div()
                            .w(px(23.))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(rgb(theme::ACCENT))
                            .child(format!("{:.0}", self.steps.read(cx).value().start())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(theme::MUTED)).child("Seed"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.seed).small()),
                    ),
            )
    }
}
