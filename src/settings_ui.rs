use crate::{Studio, theme};
use gpui::{Context, Div, Entity, div, prelude::*, px, rgb};
use gpui_component::{
    Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};

const FORM_MAX_WIDTH: f32 = 560.;

fn form_width(viewport: f32) -> f32 {
    let inset = if viewport < 480. { 12. } else { 24. };
    (viewport - 2. * inset).clamp(0., FORM_MAX_WIDTH)
}

fn field(label: &'static str, input: &Entity<InputState>, editable: bool) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_sm().child(label))
        // Size the wrapper as well as the component, including when the value is empty.
        .child(
            div()
                .w_full()
                .min_w_0()
                .child(Input::new(input).w_full().disabled(!editable)),
        )
}

impl Studio {
    pub(crate) fn settings_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("open-app-settings")
            .ghost()
            .small()
            .w(px(34.))
            .h(px(34.))
            .icon(Icon::empty().path("icons/app-settings.svg"))
            .tooltip("配置设置")
            .tab_stop(true)
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_open = true;
                cx.notify();
            }))
    }

    pub(crate) fn render_settings(&self, viewport: f32, cx: &mut Context<Self>) -> Div {
        let view = self.scene_agent.read(cx);
        let [endpoint, key, model] = view.connection_inputs();
        let editable = view.connection_editable();
        let form = div().w(px(form_width(viewport))).flex().flex_col().gap_3()
            .child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child("对话模型"))
            .child(div().w_full().flex().flex_col().gap_3().p_4().rounded(px(14.))
                .border_1().border_color(gpui::rgba(theme::GLASS_HAIRLINE)).bg(gpui::rgba(theme::GLASS_CARD)).shadow(theme::card_shadow())
                .child(field("服务地址（HTTPS）", endpoint, editable))
                .child(field("API Key", key, editable))
                .child(field("模型 ID", model, editable))
                .child(div().text_xs().text_color(rgb(theme::MUTED))
                    .child("兼容 Chat Completions。连接设置仅本次运行有效；换地址会清空密钥。"))
                .when(!editable, |form| form.child(div().text_xs().text_color(rgb(theme::MUTED))
                    .child("创作助手正在运行，结束后可编辑。"))))
            .child(div().text_xs().text_color(rgb(theme::MUTED))
                .child("这里只配置创作助手，不是生图接口。填写不联网；发送对话时才调用，可能计费，不上传图片。"));
        div()
            .size_full()
            .font_family(self.ui_font.clone())
            .flex()
            .flex_col()
            .bg(gpui::rgba(theme::GLASS_WINDOW))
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
                    .bg(gpui::rgba(theme::GLASS_BAR))
                    .child(
                        Button::new("close-app-settings")
                            .small()
                            .ghost()
                            .icon(IconName::ChevronLeft)
                            .label("返回工作台")
                            .tab_stop(true)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("配置设置"),
                    ),
            )
            .child(
                div()
                    .id("app-settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(div().w_full().flex().justify_center().py_4().child(form)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_form_preserves_gutters_at_narrow_and_wide_window_sizes() {
        assert_eq!(form_width(340.), 316.);
        assert_eq!(form_width(480.), 432.);
        assert_eq!(form_width(1100.), 560.);
        assert_eq!(form_width(10.), 0.);
    }
}
