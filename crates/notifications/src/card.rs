//! One popup card's content: its header, body, pictures, reply field and
//! actions, the gestures on it, and where a click on it goes.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use super::activate::{INLINE_REPLY_KEY, Place, run_action, visible_actions};
use super::menu::card_menu;
use super::stack::{CARD_WIDTH, State, reflow};
use super::timers::{pause_timers, resume_timers};
use swaypplet_notifyd::group::describe;
use swaypplet_notifyd::{CloseReason, ImageSource, Notification, Urgency};
use swaypplet_notifyd::{store, store::NotificationStore};
use swaypplet_ui::anim;

// Drag-to-dismiss: how far before the gesture takes the event sequence off
// the click handler, and how far before releasing means "gone".
const DRAG_CLAIM_PX: f64 = 8.0;
const DRAG_DISMISS_PX: f64 = 72.0;

/// How many sender colours there are: the categorical slots of the design
/// system (`--cat-1` … `--cat-6`, `ui::rail` and `ui::set_category`), none of
/// them the red the URGENT chip owns.
pub const ACCENTS: u64 = swaypplet_ui::ui::CATEGORIES as u64;

/// Which accent a sender gets, 1 to [`ACCENTS`], from its name.
///
/// The point is that two senders look different and one sender looks the
/// same every time, including across restarts — so this is a written-out
/// FNV-1a rather than `DefaultHasher`, whose value is a std implementation
/// detail and not something a colour should depend on.
///
/// Case-folded, because "Backup" and "BACKUP" are one sender wearing two
/// hats, and the header prints the name uppercased anyway.
fn accent_for(app: &str) -> u8 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in app.to_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (hash % ACCENTS) as u8 + 1
}

/// Icon size inside the 40 px concentric icon well.
const ICON_PX: i32 = 22;
/// Thumbnail size when the notification carries its own photo/avatar.
const THUMB_PX: i32 = 40;
/// A picture at least this wide, and at least this much wider than it is
/// tall, is a screenshot or a banner rather than an avatar, so it goes under
/// the text at full card width instead of into the leading slot.
const WIDE_MIN_PX: i32 = 192;
const WIDE_MIN_ASPECT: f64 = 1.45;

/// Build a paintable widget for an image source, or `None` when it cannot be
/// resolved — a missing file or an icon name no theme has. Callers fall back
/// rather than showing a broken-image placeholder, because a card with no
/// picture reads better than a card with a question mark in it.
fn image_widget(src: &ImageSource, px: i32) -> Option<gtk4::Widget> {
    use gtk4::prelude::*;
    let image = match src {
        ImageSource::Named(name) => {
            let display = gtk4::gdk::Display::default()?;
            let theme = gtk4::IconTheme::for_display(&display);
            if !theme.has_icon(name) {
                return None;
            }
            gtk4::Image::from_icon_name(name)
        }
        ImageSource::Path(path) => {
            if !path.is_file() {
                return None;
            }
            gtk4::Image::from_file(path)
        }
        ImageSource::Data(d) => {
            let bytes = gtk4::glib::Bytes::from(&d.data);
            let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
                &bytes,
                gtk4::gdk_pixbuf::Colorspace::Rgb,
                d.has_alpha,
                d.bits_per_sample,
                d.width,
                d.height,
                d.rowstride,
            );
            let texture = gtk4::gdk::Texture::for_pixbuf(&pixbuf);
            gtk4::Image::from_paintable(Some(&texture))
        }
    };
    image.set_pixel_size(px);
    Some(image.upcast())
}

/// A square cover-cropped picture for the leading 40 px thumbnail slot so
/// non-square avatars and photos fill their rounded squircle edge-to-edge
/// without letterbox bars.
fn cover_picture(src: &ImageSource, px: i32) -> Option<gtk4::Widget> {
    let picture = match src {
        ImageSource::Data(d) => {
            let bytes = gtk4::glib::Bytes::from(&d.data);
            let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
                &bytes,
                gtk4::gdk_pixbuf::Colorspace::Rgb,
                d.has_alpha,
                d.bits_per_sample,
                d.width,
                d.height,
                d.rowstride,
            );
            let texture = gtk4::gdk::Texture::for_pixbuf(&pixbuf);
            gtk4::Picture::for_paintable(&texture)
        }
        ImageSource::Path(path) => {
            if !path.is_file() {
                return None;
            }
            gtk4::Picture::for_filename(path)
        }
        ImageSource::Named(_) => return None,
    };
    picture.set_content_fit(gtk4::ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_size_request(px, px);
    Some(picture.upcast())
}

/// The tallest a wide picture stands on a card.
const WIDE_MAX_HEIGHT: f64 = 140.0;

/// A wide picture at its own aspect, as tall as the card's width makes it
/// (at most [`WIDE_MAX_HEIGHT`]), covering its frame: no square box around
/// a 16:9 screenshot with the frame's fill showing above and below it.
fn wide_picture(src: &ImageSource, width: i32) -> Option<gtk4::Widget> {
    let (picture, w, h) = match src {
        ImageSource::Data(d) => {
            let bytes = gtk4::glib::Bytes::from(&d.data);
            let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
                &bytes,
                gtk4::gdk_pixbuf::Colorspace::Rgb,
                d.has_alpha,
                d.bits_per_sample,
                d.width,
                d.height,
                d.rowstride,
            );
            let texture = gtk4::gdk::Texture::for_pixbuf(&pixbuf);
            (gtk4::Picture::for_paintable(&texture), d.width, d.height)
        }
        ImageSource::Path(path) => {
            let (_, w, h) = gtk4::gdk_pixbuf::Pixbuf::file_info(path)?;
            (gtk4::Picture::for_filename(path), w, h)
        }
        ImageSource::Named(_) => return None,
    };
    if w <= 0 || h <= 0 {
        return None;
    }
    let height = (f64::from(width) * f64::from(h) / f64::from(w)).min(WIDE_MAX_HEIGHT);
    picture.set_content_fit(gtk4::ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_hexpand(true);
    picture.set_size_request(-1, height.round() as i32);
    Some(picture.upcast())
}

/// Whether a picture should be laid out as a wide banner. Only the geometry
/// decides, and for files it is read from the header rather than by decoding
/// the whole image.
fn is_wide_picture(src: &ImageSource) -> bool {
    let (w, h) = match src {
        ImageSource::Data(d) => (d.width, d.height),
        ImageSource::Path(path) => match gtk4::gdk_pixbuf::Pixbuf::file_info(path) {
            Some((_, w, h)) => (w, h),
            None => return false,
        },
        // A themed name is an icon by definition.
        ImageSource::Named(_) => return false,
    };
    if h <= 0 {
        return false;
    }
    w >= WIDE_MIN_PX && (w as f64 / h as f64) >= WIDE_MIN_ASPECT
}

/// How old a notification reads on the card. Short forms, because this sits
/// in a header beside the app name and competes with it for width.
///
/// Anything under a minute is "now": a card that just arrived does not need
/// its age, and a per-second countdown would be a loop the bar's cadence
/// budget (P7) does not pay for.
pub(super) fn age_label(ts: std::time::SystemTime, now: std::time::SystemTime) -> Option<String> {
    let secs = now.duration_since(ts).ok()?.as_secs();
    (secs >= 60).then(|| swaypplet_base_core::fmt::ago(secs, swaypplet_base_core::fmt::Ago::Bare))
}

/// A body long enough that the 3-line cap will hide part of it, so the card
/// earns an expander. Counted on the text rather than measured after layout:
/// the answer is needed while building the card, before it has an allocation.
fn body_is_truncated(body: &str) -> bool {
    body.lines().count() > 3 || body.chars().count() > 140
}

/// Critical, in the material instead of around it. What this replaced was a
/// 2 px red border pulsing at 0.7 s over squared-off corners: an error
/// dialog's language, drawn on top of the glass rather than in it, and the
/// one thing on screen shouting while the rest of the panel stays calm. The
/// urgency is three quiet channels now: the glass itself runs warm, its
/// hairline picks up the same red, and the header carries the word. The
/// card's radius stays, because a corner only reads as "squarer" beside a
/// card that isn't, and the shape channel is the chip, which needs nothing
/// to compare itself against.
pub(super) fn set_critical_class(card: &gtk4::Box, notif: &Notification) {
    swaypplet_ui::ui::set_card_tint(
        card,
        swaypplet_ui::ui::CardTint::Danger,
        notif.urgency == Urgency::Critical,
    );
}

/// Categories whose notifications are status reports rather than messages:
/// nothing to read, nothing to act on, and a full card around three words
/// reads as an empty box. Prefixes, because the spec's categories are
/// dotted and senders extend them (`device.added`, `device.removed`).
const COMPACT_CATEGORIES: &[&str] = &["device", "x-swaypplet.osd"];

/// Whether a notification wants the one-line template.
///
/// Two ways in. A transient toast with nothing to read or press is one by
/// construction — volume, brightness and this machine's own "nothing to jump
/// to" all land here. A category can also say so outright, which catches the
/// senders that describe what they are without setting `transient`.
fn is_compact(notif: &Notification) -> bool {
    if !notif.actions.is_empty() || !notif.body.is_empty() {
        return false;
    }
    if notif.transient {
        return true;
    }
    notif.category.as_deref().is_some_and(|c| {
        COMPACT_CATEGORIES
            .iter()
            .any(|p| c == *p || c.starts_with(&format!("{p}.")))
    })
}

/// (Re)build a card's content. The card box itself persists across
/// `replaces_id` updates (keeping its z-order and transform); everything
/// inside — including gesture handlers — is rebuilt with fresh store refs.
///
/// `earlier` is the rest of the sender's group behind this card, newest
/// first (`swaypplet_notifyd::group`): counted in the header and
/// listed under a disclosure. Empty for a card that stands alone.
///
/// Returns the age label, if the card has one, so the stack can retitle it on
/// the minute tick without rebuilding the card underneath the pointer.
pub(super) fn populate_card(
    card: &gtk4::Box,
    notif: &Notification,
    store: &Rc<RefCell<NotificationStore>>,
    st: &Rc<RefCell<State>>,
    earlier: &[Notification],
) -> Option<gtk4::Label> {
    swaypplet_ui::ui::clear_children(&card);

    let compact = is_compact(notif);
    if compact {
        card.add_css_class("compact");
        let line = swaypplet_ui::ui::hbox(3);
        line.set_hexpand(true);
        if let Some(widget) = leading_picture(notif, None, true) {
            line.append(&widget);
        } else if !notif.app_name.is_empty() {
            let dot = swaypplet_ui::ui::dot(usize::from(accent_for(&notif.app_name)));
            line.append(&dot);
        }
        let summary = swaypplet_ui::ui::text(
            &notif.summary,
            swaypplet_ui::ui::Text::TitleSm,
            swaypplet_ui::ui::Tone::Fg,
        );
        summary.set_halign(gtk4::Align::Fill);
        summary.set_valign(gtk4::Align::Center);
        summary.set_hexpand(true);
        summary.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        summary.set_max_width_chars(1);
        line.append(&summary);
        if !notif.app_name.is_empty() {
            let app = swaypplet_ui::ui::overline(&notif.app_name, swaypplet_ui::ui::Tone::Faint);
            app.set_valign(gtk4::Align::Center);
            line.append(&app);
        }
        line.add_controller(drag_to_dismiss(notif, store, st));
        line.add_controller(click_gesture(notif, store));
        card.append(&line);
        card.update_property(&[gtk4::accessible::Property::Label(&notif.summary)]);
        return None;
    }
    card.remove_css_class("compact");

    let hbox = swaypplet_ui::ui::hbox(4);

    // A picture wide enough to be a screenshot or a banner goes under the
    // text at full width; anything else is a thumbnail or icon well in the
    // leading slot.
    let wide = notif.image.as_ref().filter(|i| is_wide_picture(i));
    if let Some(widget) = leading_picture(notif, wide, false) {
        hbox.append(&widget);
    }

    // Text content
    let vbox = swaypplet_ui::ui::vbox(2);
    vbox.set_hexpand(true);
    vbox.set_valign(gtk4::Align::Center);

    // max_width_chars(1) collapses each label's natural width so the card's
    // CARD_WIDTH size request is what drives allocation — a larger cap
    // becomes the natural width and can push the card past the window (see
    // reflow). Fill + xalign(0) makes the label span that allocation and
    // ellipsize/wrap there instead of shrinking to the collapsed natural.
    let count = earlier.len() + 1;
    let menu_btn = (!compact).then(|| menu_button(notif, store, st));
    let mut menu_slot = menu_btn;
    let age_label_handle = header(notif, count, &mut menu_slot).map(|(header, age)| {
        vbox.append(&header);
        age
    });

    let summary = swaypplet_ui::ui::text(
        &notif.summary,
        swaypplet_ui::ui::Text::TitleSm,
        swaypplet_ui::ui::Tone::Fg,
    );
    summary.set_halign(gtk4::Align::Fill);
    summary.set_hexpand(true);
    summary.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    summary.set_max_width_chars(1);
    if let Some(btn) = menu_slot.take() {
        let title_row = swaypplet_ui::ui::hbox(2);
        title_row.append(&summary);
        title_row.append(&btn);
        vbox.append(&title_row);
    } else {
        vbox.append(&summary);
    }

    body_text(&vbox, notif, st);

    // The content column's width: the card less its padding either side.
    let column = CARD_WIDTH - 2 * swaypplet_tokens::space(5);
    if let Some(widget) = wide.and_then(|src| wide_picture(src, column)) {
        let frame = swaypplet_ui::ui::thumb_nested();
        frame.append(&widget);
        frame.add_css_class("notification-picture");
        frame.set_halign(gtk4::Align::Fill);
        vbox.append(&frame);
    }

    // Progress bar
    if let Some(progress) = notif.progress {
        let bar = swaypplet_ui::ui::progress(progress as f64 / 100.0);
        bar.set_hexpand(true);
        bar.add_css_class("notification-progress");
        swaypplet_ui::ui::set_breathing(&bar, true);
        vbox.append(&bar);
    }

    if let Some(entry) = reply_field(notif, store, st) {
        vbox.append(&entry);
    }

    if let Some(actions) = action_buttons(notif, store) {
        vbox.append(&actions);
    }

    if let Some(list) = earlier_list(earlier, st) {
        vbox.append(&list);
    }

    hbox.append(&vbox);
    hbox.set_hexpand(true);
    hbox.add_controller(drag_to_dismiss(notif, store, st));
    hbox.add_controller(click_gesture(notif, store));

    card.append(&hbox);
    // A screen reader hears the count with the card, not only a number in
    // its header.
    let label = match describe(count, &notif.app_name) {
        Some(group) => format!("{group}. Newest: {}", notif.summary),
        None => notif.summary.clone(),
    };
    card.update_property(&[gtk4::accessible::Property::Label(&label)]);
    age_label_handle
}

/// The sender's earlier notifications, under a disclosure: a line each,
/// newest first. The card grows when it opens, so the stack reflows once the
/// reveal has finished.
fn earlier_list(earlier: &[Notification], st: &Rc<RefCell<State>>) -> Option<gtk4::Widget> {
    if earlier.is_empty() {
        return None;
    }
    let d = swaypplet_ui::ui::disclosure(&format!("{} earlier", earlier.len()));
    d.set_flush(true);
    d.root.add_css_class("notification-earlier");
    let now = std::time::SystemTime::now();
    for n in earlier {
        let line = swaypplet_ui::ui::hbox(2);
        let summary = swaypplet_ui::ui::text(
            &n.summary,
            swaypplet_ui::ui::Text::Body,
            swaypplet_ui::ui::Tone::Muted,
        );
        summary.set_halign(gtk4::Align::Fill);
        summary.set_hexpand(true);
        summary.set_xalign(0.0);
        summary.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        summary.set_max_width_chars(1);
        line.append(&summary);
        let age = swaypplet_ui::ui::text(
            &age_label(n.timestamp, now).unwrap_or_default(),
            swaypplet_ui::ui::Text::Caption,
            swaypplet_ui::ui::Tone::Faint,
        );
        swaypplet_ui::ui::set_numeric(&age, true);
        line.append(&age);
        d.body.append(&line);
    }
    let st = st.clone();
    d.revealer
        .connect_child_revealed_notify(move |_| reflow(&st));
    Some(d.root.upcast())
}

/// The picture in the card's leading slot: a photo/avatar as a concentric
/// 40 px thumbnail, or a themed/symbolic icon centred inside a padded 40 px
/// concentric well. On a compact one-line toast, a bare 20 px icon sits
/// inline without expanding the capsule height.
fn leading_picture(
    notif: &Notification,
    wide: Option<&ImageSource>,
    compact: bool,
) -> Option<gtk4::Widget> {
    let leading = if wide.is_some() {
        notif.icon.as_ref()
    } else {
        notif.image.as_ref().or(notif.icon.as_ref())
    }?;
    if compact {
        let widget = image_widget(leading, 20)?;
        widget.set_valign(gtk4::Align::Center);
        return Some(widget);
    }
    match leading {
        ImageSource::Named(_) => {
            let icon = image_widget(leading, ICON_PX)?;
            let well = swaypplet_ui::ui::icon_well(&icon);
            Some(well.upcast())
        }
        ImageSource::Path(_) | ImageSource::Data(_) => {
            let widget = cover_picture(leading, THUMB_PX)?;
            let frame = swaypplet_ui::ui::thumb_nested();
            frame.set_valign(gtk4::Align::Start);
            frame.append(&widget);
            Some(frame.upcast())
        }
    }
}

/// The header row, and the age label in it. Task attribution (vision O2 —
/// "T<N>" says whose background session this is) ahead of the app name, with
/// the card's age closing it out on the right. One label carries both
/// channels: the number is the shape, its accent the hue (P3), so a separate
/// dot would only repeat it. `None` when the card has nothing to put in a
/// header, and so no header.
fn header(
    notif: &Notification,
    count: usize,
    menu_btn: &mut Option<gtk4::Button>,
) -> Option<(gtk4::Box, gtk4::Label)> {
    let header = swaypplet_ui::ui::hbox(3);
    header.add_css_class("notification-header");
    let critical = notif.urgency == Urgency::Critical;

    if critical {
        let urgent = swaypplet_ui::ui::badge("URGENT", swaypplet_ui::ui::BadgeTone::Alert);
        swaypplet_ui::ui::overline::adopt(&urgent);
        urgent.set_valign(gtk4::Align::Center);
        header.append(&urgent);
    }
    // Task attribution: the number is the shape channel and its categorical
    // colour the hue (P3), so one label carries both and a separate dot would
    // only repeat it. Tasks 1–4 take the first four slots, as the bar does.
    if let Some(task) = notif.task {
        let num = swaypplet_ui::ui::overline(&format!("T{task}"), swaypplet_ui::ui::Tone::Fg);
        num.set_valign(gtk4::Align::Center);
        if (1..=4).contains(&task) {
            swaypplet_ui::ui::set_category(&num, usize::from(task));
        }
        header.append(&num);
    }
    // Sender identity: a softly tinted categorical stadium tag (`ui::tag`)
    // with a precision 6 px dot, replacing the vertical edge bar that clashed
    // with 33 px liquid-glass corners. Critical cards already wear red urgency
    // on the glass and badge, so the sender stays calm muted text.
    if !notif.app_name.is_empty() {
        if critical {
            let app_label =
                swaypplet_ui::ui::overline(&notif.app_name, swaypplet_ui::ui::Tone::Muted);
            app_label.set_halign(gtk4::Align::Fill);
            app_label.set_valign(gtk4::Align::Center);
            app_label.set_hexpand(true);
            app_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            app_label.set_max_width_chars(1);
            header.append(&app_label);
        } else {
            let slot = usize::from(accent_for(&notif.app_name));
            let tag = swaypplet_ui::ui::tag(&notif.app_name, slot);
            header.append(&tag);
        }
    }

    let has_leading = header.first_child().is_some();

    // How many notifications this sender's card stands for. Says "there is
    // more of this" without spending a slot per copy.
    let count_badge = describe(count, &notif.app_name).map(|words| {
        let badge =
            swaypplet_ui::ui::badge(&count.to_string(), swaypplet_ui::ui::BadgeTone::Neutral);
        swaypplet_ui::ui::set_numeric(&badge, true);
        badge.set_valign(gtk4::Align::Center);
        badge.set_tooltip_text(Some(&words));
        badge
    });

    if !has_leading && count_badge.is_none() {
        return None;
    }

    // Flexible spacer when no expanding label already fills the header middle,
    // so leading tags hug left and trailing metadata/menu hug right.
    if !critical || notif.app_name.is_empty() {
        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        header.append(&spacer);
    }
    if let Some(badge) = count_badge {
        header.append(&badge);
    }

    // Age. Built for every card that has a header, empty until the card is a
    // minute old, so the minute tick has something to write into.
    let age = swaypplet_ui::ui::text(
        &age_label(notif.timestamp, std::time::SystemTime::now()).unwrap_or_default(),
        swaypplet_ui::ui::Text::Caption,
        swaypplet_ui::ui::Tone::Faint,
    );
    swaypplet_ui::ui::set_numeric(&age, true);
    age.set_halign(gtk4::Align::End);
    age.set_valign(gtk4::Align::Center);
    header.append(&age);
    if let Some(btn) = menu_btn.take() {
        btn.set_valign(gtk4::Align::Center);
        header.append(&btn);
    }
    Some((header, age))
}

/// The body text, capped at three lines, and the button that lifts the cap
/// when the body is long enough to need it.
fn body_text(vbox: &gtk4::Box, notif: &Notification, st: &Rc<RefCell<State>>) {
    if !notif.body.is_empty() {
        let markup = super::markup::sanitize(&notif.body);
        let body = gtk4::Label::builder()
            .label(&markup)
            .use_markup(true)
            .halign(gtk4::Align::Fill)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .max_width_chars(1)
            .lines(3)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        // Body sits one ink step under the semibold summary so the title
        // leads at a glance while the body still clears APCA over glass.
        swaypplet_ui::ui::set_text_style(
            &body,
            swaypplet_ui::ui::Text::Body,
            swaypplet_ui::ui::Tone::Muted,
        );
        vbox.append(&body);

        // The rest of a long body is one click away rather than only in the
        // centre. A button, not a hover reveal (P8).
        if body_is_truncated(&notif.body) {
            let more = swaypplet_ui::ui::button_with(
                swaypplet_ui::ui::Face::Label("more"),
                swaypplet_ui::ui::Kind::Flat,
                swaypplet_ui::ui::Size::Small,
            );
            swaypplet_ui::ui::set_quiet(&more, true);
            more.add_css_class("notification-expand");
            more.set_halign(gtk4::Align::Start);
            let body_c = body.clone();
            let st_c = st.clone();
            more.connect_clicked(move |btn| {
                let expanded = body_c.lines() < 0;
                // Both properties, together, or the button does the opposite
                // of what it says. The line cap only holds while the label
                // can ellipsize, and an ellipsizing label with no cap does
                // not wrap at all: `lines(-1)` on its own left the whole body
                // on one ellipsized line, so "more" showed *less* than the
                // three lines it replaced (55 px of body down to 19).
                let (lines, ellipsize) = if expanded {
                    (3, gtk4::pango::EllipsizeMode::End)
                } else {
                    (-1, gtk4::pango::EllipsizeMode::None)
                };
                body_c.set_lines(lines);
                body_c.set_ellipsize(ellipsize);
                btn.set_label(if expanded { "more" } else { "less" });
                // The card's height changed, so the stack has to re-measure
                // and re-stack around it.
                reflow(&st_c);
            });
            vbox.append(&more);
        }
    }
}

/// The inline reply field. The sender offers an `inline-reply` action whose
/// label is the placeholder; the text comes back on `NotificationReplied`
/// rather than as an action, because it is content, not a button press.
fn reply_field(
    notif: &Notification,
    store: &Rc<RefCell<NotificationStore>>,
    st: &Rc<RefCell<State>>,
) -> Option<gtk4::Entry> {
    let (_, placeholder) = notif
        .actions
        .iter()
        .find(|(key, _)| key == INLINE_REPLY_KEY)?;
    let entry = gtk4::Entry::builder()
        .placeholder_text(placeholder)
        .hexpand(true)
        .build();
    swaypplet_ui::ui::entry::adopt(&entry, swaypplet_ui::ui::FieldSize::Normal);
    entry.add_css_class("notification-reply");
    let id = notif.id;
    let store_c = store.clone();
    let resident = notif.resident;
    entry.connect_activate(move |e| {
        let text = e.text();
        if text.is_empty() {
            return;
        }
        store::store_reply(&store_c, id, &text);
        e.set_text("");
        if !resident {
            store::store_close(&store_c, id, CloseReason::Dismissed);
        }
    });
    // The surface is already on-demand by the time a card with this field
    // is on screen (see sync_keyboard_mode); the click only has to move
    // GTK's own focus onto the entry.
    // Both controllers reach the entry through themselves: a handle to the
    // entry in its own controller is the entry holding itself.
    let click = gtk4::GestureClick::new();
    click.connect_pressed(move |g, _, _, _| {
        if let Some(entry) = g.widget() {
            entry.grab_focus();
        }
    });
    entry.add_controller(click);

    // Escape hands the keyboard straight back, so the surface can never
    // be left holding focus with no obvious way out.
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed(move |keys, key, _, _| {
        if key == gtk4::gdk::Key::Escape {
            let Some(entry_c) = keys.widget().and_downcast::<gtk4::Entry>() else {
                return gtk4::glib::Propagation::Stop;
            };
            // Give the keyboard back by dropping the field's focus. The
            // surface stays on-demand until the card itself goes, which
            // costs nothing: on-demand never takes focus unasked.
            entry_c.set_text("");
            if let Some(root) = entry_c.root() {
                root.set_focus(None::<&gtk4::Widget>);
            }
            return gtk4::glib::Propagation::Stop;
        }
        gtk4::glib::Propagation::Proceed
    });
    entry.add_controller(keys);

    // Typing must not race the auto-dismiss timer out from under the
    // sentence being written.
    let st_c = st.clone();
    let focus = gtk4::EventControllerFocus::new();
    focus.connect_enter(move |_| pause_timers(&st_c));
    let st_c = st.clone();
    focus.connect_leave(move |_| resume_timers(&st_c));
    entry.add_controller(focus);
    Some(entry)
}

/// The action buttons, one per action the sender offers other than the
/// default (the card itself) and the inline reply (its own field). `None`
/// when the sender offers none.
fn action_buttons(
    notif: &Notification,
    store: &Rc<RefCell<NotificationStore>>,
) -> Option<gtk4::Box> {
    if notif.actions.is_empty() {
        return None;
    }
    let actions_box = swaypplet_ui::ui::hbox(3);
    actions_box.add_css_class("notification-actions");

    for action in visible_actions(notif, Place::Popup) {
        let btn = gtk4::Button::builder().build();
        // With `action-icons` the key names an icon rather than being an
        // opaque token, and the label is the tooltip instead.
        if let Some(icon) = action.icon
            && let Some(display) = gtk4::gdk::Display::default()
            && gtk4::IconTheme::for_display(&display).has_icon(icon)
        {
            btn.set_child(Some(&gtk4::Image::from_icon_name(icon)));
            btn.set_tooltip_text(Some(action.label));
        } else {
            btn.set_label(action.label);
        }
        swaypplet_ui::ui::button::adopt(
            &btn,
            swaypplet_ui::ui::Kind::Secondary,
            swaypplet_ui::ui::Size::Normal,
        );

        let id = notif.id;
        let store_c = store.clone();
        let key = action.key.to_string();
        let resident = notif.resident;
        btn.connect_clicked(move |_| run_action(&store_c, id, &key, resident));
        actions_box.append(&btn);
    }

    Some(actions_box)
}

/// Snooze and mute live behind one visible button rather than only behind
/// a right-click, so they exist for someone who never dwells (P8). It is
/// the card's only trailing control: closing has three ways in already
/// (right-click, middle-click, drag) and none of them costs a widget.
fn menu_button(
    notif: &Notification,
    store: &Rc<RefCell<NotificationStore>>,
    st: &Rc<RefCell<State>>,
) -> gtk4::Button {
    let more_btn = swaypplet_ui::ui::button_with(
        swaypplet_ui::ui::Face::Glyph {
            glyph: "⋯",
            tooltip: "Snooze, mute, dismiss all",
        },
        swaypplet_ui::ui::Kind::Flat,
        swaypplet_ui::ui::Size::Small,
    );
    swaypplet_ui::ui::set_quiet(&more_btn, true);
    more_btn.set_valign(gtk4::Align::Center);
    let menu = card_menu(notif, store, st);
    menu.set_parent(&more_btn);
    // GTK4 hands a popover's parent no ownership, so one that outlives
    // its button is a leak the toolkit complains about by name
    // ("Finalizing GtkButton, but it still has children left"). Cards are
    // rebuilt on every replaces_id update, so this is per notification.
    let menu_c = menu.clone();
    more_btn.connect_destroy(move |_| menu_c.unparent());
    more_btn.connect_clicked(move |_| menu.popup());
    more_btn
}

/// Drag the card aside to dismiss it. Once the pointer has clearly
/// committed, the drag claims the event sequence so the click gesture
/// below never fires — otherwise flicking a card away would also focus
/// the app it came from.
fn drag_to_dismiss(
    notif: &Notification,
    store: &Rc<RefCell<NotificationStore>>,
    st: &Rc<RefCell<State>>,
) -> gtk4::GestureDrag {
    let drag = gtk4::GestureDrag::new();
    {
        let st_c = st.clone();
        let id = notif.id;
        drag.connect_drag_update(move |g, dx, _| {
            if dx.abs() > DRAG_CLAIM_PX {
                g.set_state(gtk4::EventSequenceState::Claimed);
            }
            // Only outward: dragging a right-anchored card leftward would
            // pull it across the screen rather than off it.
            let dx = dx.max(0.0);
            // Fade with distance, so the card reads as leaving rather than
            // sliding. The surface carries both, so the frost goes with it.
            let alpha = (1.0 - dx / (DRAG_DISMISS_PX * 1.6)).clamp(0.0, 1.0);
            if let Some(card) = st_c
                .borrow()
                .cards
                .iter()
                .find(|c| c.id == id && !c.exiting)
            {
                card.surface.drag_to(dx, alpha);
            }
        });
    }
    {
        let st_c = st.clone();
        let store_c = store.clone();
        let id = notif.id;
        drag.connect_drag_end(move |_, dx, _| {
            if dx >= DRAG_DISMISS_PX {
                store::store_close(&store_c, id, CloseReason::Dismissed);
            } else if let Some(card) = st_c
                .borrow()
                .cards
                .iter()
                .find(|c| c.id == id && !c.exiting)
            {
                card.surface
                    .settle_back(anim::ms(swaypplet_tokens::motion::MOVE));
            }
        });
    }
    drag
}

/// Left click goes where the notification came from; right click makes it
/// go away. Middle click keeps doing what right click now does, because
/// the muscle memory costs nothing to honour.
fn click_gesture(
    notif: &Notification,
    store: &Rc<RefCell<NotificationStore>>,
) -> gtk4::GestureClick {
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(0);
    let id = notif.id;
    let store_c = store.clone();
    // The card is rebuilt whenever what it shows changes, so this is the
    // notification on it.
    let shown = notif.clone();
    gesture.connect_released(move |g, _, _, _| match g.current_button() {
        gtk4::gdk::BUTTON_MIDDLE | gtk4::gdk::BUTTON_SECONDARY => {
            store::store_close(&store_c, id, CloseReason::Dismissed);
        }
        gtk4::gdk::BUTTON_PRIMARY => super::activate::activate(&shown, &store_c, || {}),
        _ => {}
    });
    gesture
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Every notification builds a card, and a `replaces_id` update builds
    /// it again: a card must be freed with its last handle, `⋯` menu and
    /// reply field included. The menu's items once held their own popover,
    /// and the reply field its own entry.
    #[test]
    fn a_dropped_card_is_freed() {
        swaypplet_ui::gtk_test::run("notification card freed", || {
            let store = Rc::new(RefCell::new(NotificationStore::new()));
            let st = Rc::new(RefCell::new(State {
                app: gtk4::Application::builder().build(),
                cards: Vec::new(),
                store: store.clone(),
                hovered: false,
                age_timer: None,
                sway: None,
                last_screen: None,
            }));
            let notif = Notification {
                id: 7,
                app_name: "Chat".into(),
                summary: "Ada".into(),
                body: "x".repeat(400),
                actions: vec![
                    ("default".into(), "Open".into()),
                    ("inline-reply".into(), "Reply".into()),
                    ("later".into(), "Later".into()),
                ],
                progress: Some(40),
                timestamp: std::time::SystemTime::now(),
                ..Default::default()
            };
            let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            let age = populate_card(&card, &notif, &store, &st, std::slice::from_ref(&notif));
            drop(age);
            swaypplet_ui::gtk_test::assert_freed("notification card", card);
        });
    }

    #[test]
    fn a_sender_keeps_one_accent_and_senders_spread_across_them() {
        // Stable: the same name is the same colour every run, which is the
        // whole reason this is not DefaultHasher.
        assert_eq!(accent_for("Backup"), accent_for("Backup"));
        // Case is not a second sender, and the header uppercases anyway.
        assert_eq!(accent_for("Backup"), accent_for("BACKUP"));
        assert_eq!(accent_for("Möte"), accent_for("möte"));

        for app in ["", "Chat", "Backup", "Kalender", "Disk", "Firefox"] {
            let a = accent_for(app);
            assert!((1..=ACCENTS as u8).contains(&a), "{app} got {a}");
        }

        // Every accent is reachable, so none of the six is dead CSS.
        let mut seen: Vec<u8> = (0..400).map(|i| accent_for(&format!("app{i}"))).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen, (1..=ACCENTS as u8).collect::<Vec<u8>>());
    }

    #[test]
    fn age_reads_as_metadata_not_a_countdown() {
        let base = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let at = |secs| age_label(base, base + Duration::from_secs(secs));
        // Under a minute has nothing worth saying, and saying it every second
        // would be a loop the cadence budget does not pay for.
        assert_eq!(at(0), None);
        assert_eq!(at(59), None);
        assert_eq!(at(60).as_deref(), Some("1m"));
        assert_eq!(at(59 * 60).as_deref(), Some("59m"));
        assert_eq!(at(3600).as_deref(), Some("1h"));
        assert_eq!(at(86_400).as_deref(), Some("1d"));
        // A clock that went backwards is not an age.
        assert_eq!(age_label(base, base - Duration::from_secs(10)), None);
    }

    #[test]
    fn only_a_long_body_earns_an_expander() {
        assert!(!body_is_truncated("one line"));
        assert!(!body_is_truncated("a\nb\nc"));
        assert!(body_is_truncated("a\nb\nc\nd"));
        assert!(body_is_truncated(&"x".repeat(141)));
        assert!(!body_is_truncated(&"x".repeat(140)));
    }

    #[test]
    fn the_compact_template_is_for_toasts_with_nothing_to_act_on() {
        let toast = Notification {
            transient: true,
            summary: "Volume 40%".into(),
            ..Default::default()
        };
        assert!(is_compact(&toast));

        // A body or an action means there is something to read or press, and
        // the one-line template has room for neither.
        assert!(!is_compact(&Notification {
            body: "something".into(),
            ..toast.clone()
        }));
        assert!(!is_compact(&Notification {
            actions: vec![("ok".into(), "OK".into())],
            ..toast.clone()
        }));
        // Anything kept in history is not a toast...
        assert!(!is_compact(&Notification {
            transient: false,
            ..toast.clone()
        }));
        // ...unless it says what it is.
        assert!(is_compact(&Notification {
            transient: false,
            category: Some("device.added".into()),
            ..toast.clone()
        }));
        assert!(is_compact(&Notification {
            transient: false,
            category: Some("device".into()),
            ..toast.clone()
        }));
        // A prefix match must not swallow an unrelated category that merely
        // starts with the same letters.
        assert!(!is_compact(&Notification {
            transient: false,
            category: Some("devicemanager.thing".into()),
            ..toast
        }));
    }
}
