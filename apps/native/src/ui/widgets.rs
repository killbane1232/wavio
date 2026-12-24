use super::*;

pub const WHITE: Color32 = Color32::WHITE;
pub const MUTED: Color32 = Color32::from_gray(154);
pub const GREEN: Color32 = Color32::from_rgb(0, 188, 128);
pub const CARD: Color32 = Color32::from_gray(41);
pub const INK: Color32 = Color32::from_gray(13);
pub const SOFT: Color32 = Color32::from_gray(210);
pub const TINT: Color32 = Color32::from_rgb(29, 56, 42);
pub const UV: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2 { x: 1., y: 1. },
};

pub fn font(size: f32, bold: bool) -> FontId {
    let size = size * 1.065;
    if bold {
        FontId::new(size, FontFamily::Name("Inter Bold".into()))
    } else {
        FontId::proportional(size)
    }
}
pub fn row(ui: &mut Ui, h: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover())
        .0
}
pub fn rect(center: Pos2, side: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(side))
}
pub fn part(r: Rect, left: f32, right: f32) -> Rect {
    Rect::from_min_max(r.min + vec2(left, 0.), r.max - vec2(right, 0.))
}
pub fn hit(ui: &mut Ui, r: Rect) -> Response {
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    ui.interact(r, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}
pub fn gradient(ui: &Ui, r: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    for (p, c) in [
        (r.left_top(), top),
        (r.right_top(), top),
        (r.left_bottom(), bottom),
        (r.right_bottom(), bottom),
    ] {
        mesh.colored_vertex(p, c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    ui.painter().add(Shape::mesh(mesh));
}
pub fn label(ui: &Ui, r: Rect, text: &str, size: f32, bold: bool, color: Color32) {
    if !ui.is_rect_visible(r) || r.width() < 1.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.replace(['\n', '\r'], " "),
        font(size, bold),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        pos2(r.left(), r.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}
pub fn center(ui: &Ui, r: Rect, text: &str, size: f32, bold: bool, color: Color32) {
    if !ui.is_rect_visible(r) {
        return;
    }
    let width = ui
        .painter()
        .layout_no_wrap(text.into(), font(size, bold), color)
        .size()
        .x;
    let size = (size * r.width() / width.max(1.)).min(size).max(size * 0.7);
    ui.painter()
        .with_clip_rect(r.intersect(ui.clip_rect()))
        .text(
            r.center(),
            Align2::CENTER_CENTER,
            text,
            font(size, bold),
            color,
        );
}
pub fn icon(ui: &Ui, p: Pos2, name: &str, size: f32, tint: Color32) {
    let r = rect(p, size);
    if !ui.is_rect_visible(r) {
        return;
    }
    let texture = crate::resources::icon_texture(ui.ctx(), name);
    ui.painter().image(texture.id(), r, UV, tint);
}
pub fn icon_button(ui: &mut Ui, r: Rect, name: &str, size: f32, color: Color32) -> bool {
    let response = hit(ui, r);
    if response.hovered() {
        ui.painter().circle_filled(
            r.center(),
            r.height().min(r.width()) * 0.48,
            Color32::from_white_alpha(20),
        );
    }
    icon(ui, r.center(), name, size, color);
    response.clicked()
}
pub fn action(ui: &mut Ui, name: &str, text: &str) -> bool {
    let r = row(ui, 54.);
    let response = hit(ui, r);
    if response.hovered() {
        ui.painter().rect_filled(r, 6, CARD);
    }
    icon(ui, r.left_center() + vec2(17., 0.), name, 24., SOFT);
    label(ui, part(r, 46., 4.), text, 16., false, WHITE);
    response.clicked()
}
pub fn button(ui: &mut Ui, text: &str) -> bool {
    let r = row(ui, 53.);
    let response = hit(ui, r);
    ui.painter().rect_filled(
        r,
        27,
        if response.is_pointer_button_down_on() {
            GREEN.gamma_multiply(0.7)
        } else {
            GREEN
        },
    );
    center(ui, part(r, 12., 12.), text, 18., true, INK);
    response.clicked()
}
pub fn input(
    ui: &mut Ui,
    r: Rect,
    text: &mut String,
    hint: &str,
    secret: bool,
    light: bool,
) -> Response {
    let edit = TextEdit::singleline(text)
        .frame(false)
        .password(secret)
        .desired_width(r.width())
        .margin(0)
        .vertical_align(Align::Center)
        .font(font(if light { 19. } else { 16. }, false))
        .hint_text(RichText::new(hint).color(if light {
            Color32::from_rgb(107, 114, 128)
        } else {
            MUTED
        }))
        .text_color(if light { INK } else { WHITE });
    let response = ui.place(r, edit);
    if response.gained_focus() {
        response.scroll_to_me(Some(Align::Center));
    }
    response
}
pub fn field(ui: &mut Ui, text: &mut String, hint: &str, secret: bool) -> Response {
    let r = row(ui, 48.);
    ui.painter().rect_filled(r, 6, CARD);
    let response = input(ui, part(r, 24., 18.), text, hint, secret, false);
    if response.has_focus() {
        ui.painter()
            .rect_stroke(r, 6, (1.5, GREEN), StrokeKind::Inside);
    }
    response
}
pub fn toggle(ui: &mut Ui, title: &str, value: &mut bool) -> bool {
    let text = ui.painter().layout(
        title.into(),
        font(16., false),
        WHITE,
        (ui.available_width() - 56.).max(40.),
    );
    let r = row(ui, (text.size().y + 22.).max(54.));
    let changed = hit(ui, r).clicked();
    if changed {
        *value = !*value;
    }
    ui.painter()
        .galley(r.left_center() - vec2(0., text.size().y / 2.), text, WHITE);
    let p = r.right_center() - vec2(22., 0.);
    ui.painter().rect_filled(
        Rect::from_center_size(p, vec2(43., 24.)),
        12,
        if *value { GREEN } else { CARD },
    );
    ui.painter()
        .circle_filled(p + vec2(if *value { 9. } else { -9. }, 0.), 9., WHITE);
    changed
}
pub fn chip(ui: &mut Ui, title: &str, active: bool) -> bool {
    let w = ui
        .painter()
        .layout_no_wrap(title.into(), font(16., true), WHITE)
        .size()
        .x
        + 32.;
    let (r, response) = ui.allocate_exact_size(vec2(w, 32.), Sense::click());
    ui.painter().rect_filled(
        r,
        16,
        if active {
            GREEN
        } else {
            Color32::from_gray(51)
        },
    );
    center(ui, r, title, 16., true, WHITE);
    ui.add_space(8.);
    response.clicked()
}
pub fn clock(seconds: u64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

impl Rustio {
    pub(super) fn art(&mut self, ui: &Ui, r: Rect, id: Option<&str>, fallback: &str) {
        if !ui.is_rect_visible(r) {
            return;
        }
        let corner = if fallback == "users" && id.is_some() {
            (r.width() / 2.).min(255.) as u8
        } else {
            6
        };
        if let Some((texture, _)) = self.cover(id) {
            ui.painter().add(
                egui::epaint::RectShape::filled(r, corner, WHITE).with_texture(texture.id(), UV),
            );
        } else {
            if fallback == "heart-filled" {
                gradient(ui, r, Color32::from_rgb(47, 126, 255), GREEN);
            } else {
                ui.painter().rect_filled(r, corner, CARD);
            }
            icon(ui, r.center(), fallback, (r.width() * 0.43).min(86.), WHITE);
        }
    }

    pub(super) fn loading(&mut self, ui: &mut Ui, key: &Query) {
        if let Some(e) = self.errors.get(key) {
            if action(ui, "refresh-cw", e) {
                self.invalidate(key);
            }
        } else {
            let r = row(ui, 70.);
            ui.place(rect(r.center(), 30.), Spinner::new().color(GREEN));
        }
    }
}
