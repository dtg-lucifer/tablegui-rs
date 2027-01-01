use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, InteractiveElement,
    Interactivity, IntoElement, ParentElement as _, Refineable as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppButtonVariant {
    #[default]
    Outline,
    Primary,
    Ghost,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppButtonSize {
    Xs,
    Sm,
    #[default]
    Md,
}

/// Custom shadcn/ui button component used consistently across the entire application.
#[derive(IntoElement)]
pub struct AppButton {
    id: ElementId,
    label: Option<SharedString>,
    icon: Option<AssetIcon>,
    variant: AppButtonVariant,
    size: AppButtonSize,
    disabled: bool,
    selected: bool,
    style: StyleRefinement,
    interactivity: Interactivity,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl AppButton {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        let mut interactivity = Interactivity::new();
        interactivity.element_id = Some(id.clone());
        Self {
            id,
            label: None,
            icon: None,
            variant: AppButtonVariant::Outline,
            size: AppButtonSize::Md,
            disabled: false,
            selected: false,
            style: StyleRefinement::default(),
            interactivity,
            on_click: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn icon(mut self, icon: impl Into<AssetIcon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn primary(mut self) -> Self {
        self.variant = AppButtonVariant::Primary;
        self
    }

    pub fn outline(mut self) -> Self {
        self.variant = AppButtonVariant::Outline;
        self
    }

    pub fn ghost(mut self) -> Self {
        self.variant = AppButtonVariant::Ghost;
        self
    }

    pub fn danger(mut self) -> Self {
        self.variant = AppButtonVariant::Danger;
        self
    }

    pub fn xs(mut self) -> Self {
        self.size = AppButtonSize::Xs;
        self
    }

    pub fn sm(mut self) -> Self {
        self.size = AppButtonSize::Sm;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl Styled for AppButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl InteractiveElement for AppButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        &mut self.interactivity
    }
}

impl Selectable for AppButton {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl DropdownMenu for AppButton {}

impl RenderOnce for AppButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, hover_bg, active_bg, border, fg): (Hsla, Hsla, Hsla, Hsla, Hsla) =
            match self.variant {
                AppButtonVariant::Primary => (
                    theme.button_primary,
                    theme.button_primary_hover,
                    theme.button_primary_active,
                    theme.button_primary_hover.opacity(0.6),
                    theme.button_primary_foreground,
                ),
                AppButtonVariant::Outline => (
                    theme.button,
                    theme.button_hover,
                    theme.button_active,
                    theme.border,
                    theme.button_foreground,
                ),
                AppButtonVariant::Ghost => (
                    gpui_kit::transparent_black(),
                    theme.button_hover,
                    theme.button_active,
                    gpui_kit::transparent_black(),
                    theme.muted_foreground,
                ),
                AppButtonVariant::Danger => (
                    theme.button_danger.opacity(0.16),
                    theme.button_danger.opacity(0.28),
                    theme.button_danger.opacity(0.36),
                    theme.button_danger.opacity(0.5),
                    theme.button_danger,
                ),
            };

        let is_icon_only = self.label.is_none() && self.icon.is_some();
        let (height, pad_x) = match self.size {
            AppButtonSize::Xs => (px(26.), if is_icon_only { px(0.) } else { px(9.) }),
            AppButtonSize::Sm => (px(28.), if is_icon_only { px(0.) } else { px(11.) }),
            AppButtonSize::Md => (px(32.), if is_icon_only { px(0.) } else { px(14.) }),
        };
        let icon_px = match self.size {
            AppButtonSize::Xs => px(13.),
            AppButtonSize::Sm => px(14.),
            AppButtonSize::Md => px(15.),
        };

        let mut el = div()
            .id(self.id)
            .h(height)
            .when(is_icon_only, |d| d.w(height))
            .when(!is_icon_only, |d| d.px(pad_x))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .border_1()
            .border_color(if self.selected { theme.primary } else { border })
            .bg(if self.selected {
                theme.primary.opacity(0.18)
            } else {
                bg
            })
            .text_color(if self.selected { theme.foreground } else { fg })
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap();

        if self.disabled {
            el = el.opacity(0.45).cursor_default();
        } else {
            el = el
                .cursor_pointer()
                .hover(move |s| {
                    s.bg(hover_bg).text_color(if matches!(
                        self.variant,
                        AppButtonVariant::Ghost
                    ) {
                        theme.foreground
                    } else {
                        fg
                    })
                })
                .active(move |s| s.bg(active_bg));
            if let Some(handler) = self.on_click {
                el = el.on_click(move |ev, window, cx| handler(ev, window, cx));
            }
        }

        if let Some(icon) = self.icon {
            el = el.child(
                Icon::new(icon)
                    .size(icon_px)
                    .text_color(if self.selected { theme.foreground } else { fg }),
            );
        }
        if let Some(label) = self.label {
            el = el.child(label);
        }

        el.style().refine(&self.style);
        el
    }
}

pub fn btn_primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> AppButton {
    AppButton::new(id).primary().label(label)
}

pub fn btn_outline(id: impl Into<ElementId>, label: impl Into<SharedString>) -> AppButton {
    AppButton::new(id).outline().label(label)
}

pub fn btn_danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> AppButton {
    AppButton::new(id).danger().label(label)
}

pub fn btn_icon(id: impl Into<ElementId>, icon: AssetIcon) -> AppButton {
    AppButton::new(id).outline().icon(icon)
}

#[derive(Debug, Clone, Copy)]
pub enum BadgeTone {
    Neutral,
    Success,
    Danger,
    Warning,
    Custom(Hsla),
}

/// Sleek shadcn/ui Card container with crisp corners and breathing space.
pub fn ui_card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .min_w_0()
        .rounded(px(6.))
        .bg(theme.sidebar)
        .border_1()
        .border_color(theme.border)
        .shadow_xs()
}

/// Card header with title, optional description, and optional trailing element.
pub fn card_header(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    trailing: Option<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_w_0()
        .px_6()
        .py_4()
        .items_center()
        .justify_between()
        .gap_4()
        .border_b_1()
        .border_color(theme.border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(title.into()),
                )
                .when_some(description, |this, desc| {
                    this.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(desc),
                    )
                }),
        )
        .when_some(trailing, |this, el| {
            this.child(div().flex_shrink_0().child(el))
        })
}

/// Page/section heading with subtitle.
pub fn section_heading(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .pb_1()
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(title.into()),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(subtitle.into()),
        )
}

/// Clean shadcn vertical form field: label + control + optional helper hint.
pub fn form_field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    hint: Option<SharedString>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground.opacity(0.9))
                .child(label.into()),
        )
        .child(control)
        .when_some(hint, |this, h| {
            this.child(div().text_xs().text_color(theme.muted_foreground).child(h))
        })
}

/// Sleek shadcn horizontal setting row: label + description on left, control on right.
pub fn setting_row(
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .min_w_0()
        .py_3()
        .items_center()
        .justify_between()
        .gap_6()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(label.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(description.into()),
                ),
        )
        .child(control)
}

/// Sleek shadcn Badge pill with crisp subtle corners.
pub fn shadcn_badge(text: impl Into<SharedString>, tone: BadgeTone, cx: &App) -> Div {
    let theme = cx.theme();
    let (bg, border, fg): (Hsla, Hsla, Hsla) = match tone {
        BadgeTone::Neutral => (theme.muted, theme.border, theme.muted_foreground),
        BadgeTone::Success => (
            Hsla::from(rgb(0x16a34a)).opacity(0.16),
            Hsla::from(rgb(0x22c55e)).opacity(0.35),
            rgb(0x4ade80).into(),
        ),
        BadgeTone::Danger => (
            theme.danger.opacity(0.16),
            theme.danger.opacity(0.4),
            theme.danger,
        ),
        BadgeTone::Warning => (
            Hsla::from(rgb(0xd97706)).opacity(0.18),
            Hsla::from(rgb(0xf59e0b)).opacity(0.4),
            rgb(0xfbbf24).into(),
        ),
        BadgeTone::Custom(c) => (c.opacity(0.18), c.opacity(0.45), theme.foreground),
    };

    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .px_2()
        .py(px(2.))
        .rounded(px(4.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(text.into())
}

/// Sleek database engine badge with crisp subtle corners.
pub fn driver_badge(
    short_code: &'static str,
    driver_bg: Hsla,
    accent_ring: Hsla,
    size_px: f32,
) -> impl IntoElement {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(5.))
        .bg(driver_bg)
        .border_1()
        .border_color(accent_ring.opacity(0.85))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(0xffffff))
        .child(short_code)
}

/// Sleek shadcn Alert / Status banner with icon.
pub fn status_banner(ok: bool, message: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (bg, border, fg, icon) = if ok {
        (
            Hsla::from(rgb(0x16a34a)).opacity(0.12),
            Hsla::from(rgb(0x22c55e)).opacity(0.35),
            Hsla::from(rgb(0x4ade80)),
            AssetIcon::CircleCheck,
        )
    } else {
        (
            theme.danger.opacity(0.12),
            theme.danger.opacity(0.4),
            theme.danger,
            AssetIcon::CircleAlert,
        )
    };

    h_flex()
        .w_full()
        .min_w_0()
        .px_3p5()
        .py_2p5()
        .gap_2p5()
        .items_center()
        .rounded(px(5.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .text_color(fg)
        .child(div().flex_shrink_0().child(Icon::new(icon).size_4().text_color(fg)))
        .child(div().flex_1().min_w_0().child(message.into()))
}

/// Sleek shadcn segmented TabsList shell.
pub fn segmented_bar(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .p(px(3.))
        .gap_1()
        .rounded(px(5.))
        .bg(theme.muted.opacity(0.65))
        .border_1()
        .border_color(theme.border)
}

/// Sleek shadcn segmented tab button.
pub fn segmented_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> AppButton {
    let btn = AppButton::new(id).xs().label(label);
    if active {
        btn.primary()
    } else {
        btn.ghost()
    }
}

/// Sleek sidebar navigation item (Settings sidebar, etc.).
pub fn sidebar_nav_item(
    id: impl Into<ElementId>,
    icon: AssetIcon,
    label: impl Into<SharedString>,
    active: bool,
    badge: Option<SharedString>,
    cx: &App,
) -> gpui_kit::Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .w_full()
        .px_3()
        .py_2p5()
        .rounded(px(5.))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_2p5()
        .border_1()
        .border_color(if active {
            theme.border
        } else {
            gpui_kit::transparent_black()
        })
        .bg(if active {
            theme.sidebar_accent
        } else {
            gpui_kit::transparent_black()
        })
        .hover(|s| {
            if active {
                s
            } else {
                s.bg(theme.sidebar_accent.opacity(0.55))
            }
        })
        .child(
            Icon::new(icon)
                .size_4()
                .text_color(if active {
                    theme.primary
                } else {
                    theme.muted_foreground
                }),
        )
        .child(
            div()
                .flex_1()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(label.into()),
        )
        .when_some(badge, |this, b| {
            this.child(
                div()
                    .px_1p5()
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(b),
            )
        })
}

/// Sleek left-rail icon button with active indicator bar and tooltip.
pub fn rail_nav_button(
    id: impl Into<ElementId>,
    icon: AssetIcon,
    tooltip_label: &'static str,
    active: bool,
    cx: &App,
) -> gpui_kit::Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .w(px(36.))
        .h(px(36.))
        .rounded(px(5.))
        .cursor_pointer()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if active {
            theme.primary.opacity(0.45)
        } else {
            gpui_kit::transparent_black()
        })
        .bg(if active {
            theme.primary.opacity(0.16)
        } else {
            gpui_kit::transparent_black()
        })
        .hover(|s| {
            if active {
                s
            } else {
                s.bg(theme.sidebar_accent.opacity(0.8))
                    .border_color(theme.border)
            }
        })
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tooltip_label).build(window, cx)
        })
        .when(active, |this| {
            this.child(
                div()
                    .absolute()
                    .left(px(-6.))
                    .w(px(3.))
                    .h(px(18.))
                    .rounded(px(2.))
                    .bg(theme.primary),
            )
        })
        .child(Icon::new(icon).size_4().text_color(if active {
            theme.primary
        } else {
            theme.muted_foreground
        }))
}

/// Clean shadcn empty state placeholder.
pub fn empty_state(
    icon: AssetIcon,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .p_10()
        .gap_2p5()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(42.))
                .h(px(42.))
                .rounded(px(6.))
                .bg(theme.muted)
                .border_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).size_5().text_color(theme.muted_foreground)),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(title.into()),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(subtitle.into()),
        )
}
