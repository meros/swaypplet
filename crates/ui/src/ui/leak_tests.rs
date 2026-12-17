//! Every building block a list builds again and again is freed with its
//! last handle (`gtk_test::assert_freed`). A block that keeps itself alive
//! leaks in every row, card and page built from it, which is how a single
//! cycle grew the panel by hundreds of MB an hour.

use gtk4::prelude::*;

use super::*;
use crate::gtk_test::{assert_freed, run};

#[test]
fn every_block_is_freed_with_its_last_handle() {
    run("building blocks freed", || {
        // `Row { root, .. }`: the other handles go with the statement.
        let Row { root, .. } = row("x", "Title", "Subtitle");
        assert_freed("row", root);
        let (b, _r) = row_button("x", "Title", "Subtitle");
        drop(_r);
        assert_freed("row_button", b);
        assert_freed("text", text("t", Text::Body, Tone::Muted));
        assert_freed("heading", heading("h"));
        assert_freed("badge", badge("3", BadgeTone::Neutral));
        assert_freed("progress", progress(0.5));
        let p = progress(0.5);
        set_breathing(&p, true);
        assert_freed("breathing progress", p);
        assert_freed("button", button("Go", Kind::Secondary));
        assert_freed(
            "button_with label",
            button_with(Face::Label("Go"), Kind::Flat, Size::Small),
        );
        assert_freed(
            "button_with glyph",
            button_with(
                Face::Glyph {
                    glyph: "x",
                    tooltip: "X",
                },
                Kind::Flat,
                Size::Normal,
            ),
        );
        let b = {
            let img: gtk4::Widget = gtk4::Image::from_icon_name("pan-down-symbolic").upcast();
            button_with(
                Face::Icon {
                    child: &img,
                    tooltip: "More",
                },
                Kind::Flat,
                Size::Small,
            )
        };
        assert_freed("button_with icon", b);
        let armed = button_with(Face::Label("Forget"), Kind::Destructive, Size::Small);
        arm(&armed, "Sure? Press again", |_| {});
        assert_freed("armed button", armed);
        let d = disclosure("3 earlier");
        let (root, header, body, rev) = (d.root, d.header, d.body, d.revealer);
        drop((header, body, rev));
        assert_freed("disclosure", root);
        let s = section("x", "Title", "Summary");
        let root = s.expander.root.clone();
        drop(s);
        assert_freed("section", root);
        assert_freed(
            "revealer",
            revealer(
                gtk4::RevealerTransitionType::SlideDown,
                swaypplet_tokens::motion::EXPAND,
            ),
        );
        assert_freed("dropdown", dropdown(&["a", "b"]));
        assert_freed("switch", switch());
        let (Row { root, .. }, _) = switch_row("Title", "Sub");
        assert_freed("switch_row", root);
        let e = gtk4::Entry::new();
        entry::adopt(&e, FieldSize::Normal);
        assert_freed("entry", e);
    });
}

#[test]
fn the_other_blocks_are_freed_too() {
    run("more building blocks freed", || {
        let p = {
            let child = vbox(0);
            child.append(&menu_item("Copy", "Ctrl+C", false));
            popover(&child, gtk4::PositionType::Bottom)
        };
        assert_freed("popover", p);
        assert_freed("menu", menu());
        assert_freed("menu_item", menu_item("Delete", "", true));
        assert_freed("chip", chip(Face::Label("x")));
        let c = {
            let img: gtk4::Widget = gtk4::Image::from_icon_name("pan-down-symbolic").upcast();
            chip(Face::Icon {
                child: &img,
                tooltip: "More",
            })
        };
        assert_freed("icon chip", c);
        assert_freed("toggle_chip", toggle_chip("All"));
        assert_freed("key", key("Ctrl"));
        assert_freed("status", status(Status::Success, "Fine"));
        let t = tile_toggle("x", "Wi-Fi");
        t.set_active(true);
        assert_freed("tile_toggle", t);
        let root = {
            let SplitTile {
                root,
                toggle,
                status,
                ..
            } = tile_split("x", "Wi-Fi");
            toggle.set_active(true);
            status.set_label("Home-5G");
            root
        };
        assert_freed("tile_split", root);
        let root = {
            let SplitTile { root, .. } = tile_split("x", "Wi-Fi");
            root
        };
        assert_freed("untouched tile_split", root);
        let root = {
            let r = slider_row("x", 0.0, 1.0, 0.1);
            r.icon_button("Mute");
            r.root.clone()
        };
        assert_freed("slider_row", root);
        let root = {
            let lead = gtk4::Label::new(Some("x"));
            level(
                &lead,
                &gtk4::Adjustment::new(0.5, 0.0, 1.0, 0.1, 0.1, 0.0),
                "Open",
            )
            .root
        };
        assert_freed("level", root);
        let root = {
            let FacePill { wrap, .. } = face_pill(24);
            wrap
        };
        assert_freed("face_pill", root);
        assert_freed("avatar", avatar("Ann", None, 32, true));
        let root = {
            let e = gtk4::Entry::new();
            field("Name", &e).root
        };
        assert_freed("field", root);
        let (scroller, view) = text_area(3);
        drop(view);
        assert_freed("text_area", scroller);
        assert_freed("thumb", thumb());
        assert_freed("thumb_nested", thumb_nested());
        let w = icon_well(&gtk4::Image::from_icon_name("folder-download-symbolic"));
        assert_freed("icon_well", w);
        assert_freed("tag", tag("CI", 3));
        // The temporaries a call takes live to the end of its statement, so
        // each is built in a statement of its own.
        let b = pick_thumb(&gtk4::Picture::new());
        assert_freed("pick_thumb", b);
        assert_freed("thumb_mark", thumb_mark("x", "Video"));
        let b = swatch(&gtk4::DrawingArea::new());
        assert_freed("swatch", b);
        assert_freed("card group", group(2));
        assert_freed("well", well());
        assert_freed("segmented", segmented());
        let b = mark(&gtk4::Label::new(Some("1")), false);
        assert_freed("mark", b);
        let b = bay(&gtk4::Label::new(Some("1")), 0);
        assert_freed("bay", b);
        assert_freed("rail", rail(Some(3)));
        assert_freed("list", list());
        let r = list_row(&gtk4::Label::new(Some("x")));
        assert_freed("list_row", r);
        assert_freed("check", check("x"));
        let stage = SpatialStage::new();
        stage.add(
            &gtk4::Box::new(gtk4::Orientation::Horizontal, 0),
            Pose::rect(0.0, 0.0, 0.0, 0.0),
        );
        assert_freed("spatial_stage with a child", stage);
        let root = {
            let e = gtk4::SearchEntry::new();
            let vf = viewfinder(&e);
            set_viewfinder_ghost(&vf, Some("Tab ▸ git status"));
            set_viewfinder_docked(&vf, true);
            assert_eq!(card::glass_radius(&vf.root), None);
            set_viewfinder_docked(&vf, false);
            assert!(card::glass_radius(&vf.root).is_some());
            vf.root
        };
        assert_freed("viewfinder", root);
        let root = {
            let s = search_sheet();
            set_search_footer_hints(&s, &[("↵", "Launch"), ("Tab", "CinemaScope")], "2 results");
            let r = row("󰀻", "Firefox", "Web Browser");
            search_row_adopt(&r.root, false);
            set_search_row_armed(&r.root, true);
            r.end
                .append(&search_pill("Tab ▸ 3", SearchPillTone::Accent));
            r.end.append(&search_swatch((104, 157, 106), 20, 20));
            let med = search_medallion(&gtk4::Label::new(Some("󰤨")), MedallionTone::Active, true);
            set_search_medallion_tone(&med, MedallionTone::Danger);
            r.root.prepend(&med);
            s.list.append(&r.root);
            let ch = search_chip("1 hour");
            set_search_chip_state(&ch, true, true);
            s.tray.append(&ch);
            s.tray.append(&search_code("SELECT 1;"));
            set_search_tray_focused(&s.tray, true);
            set_search_tray_warn(&s.tray, true);
            s.root
        };
        assert_freed("search_sheet", root);
        let root = {
            let r = workspace_rail();
            r.pills.append(&ws_pill("WS 1", 2, true));
            r.root
        };
        assert_freed("workspace_rail", root);
        let root = {
            let c = cinema_card(1);
            set_cinema_active(&c, true);
            c.root
        };
        assert_freed("cinema_card", root);
        let root = {
            let r = grading_rail();
            let p = grading_pod("Frost", 1);
            let (seg, btns) = grading_segmented(&["Auto", "Dark", "Light"]);
            set_grading_segment_active(&btns, 1);
            p.body.append(&seg);
            set_grading_pod_active(&p, true);
            r.pods.append(&p.root);
            let t = grading_toggle_state(true);
            set_grading_toggle_state(&t, false);
            r.pods.append(&t);
            set_grading_comparing(&r, true);
            r.root
        };
        assert_freed("grading_rail", root);
        let root = {
            let m = monolith_card();
            let c = monolith_tape_chip(1, "2*21", "42");
            set_monolith_chip_active(&c, true);
            m.tape_list.append(&c.root);
            set_monolith_compact(&m, true);
            set_monolith_copied(&m, true);
            set_monolith_muted(&m, true);
            m.root
        };
        assert_freed("monolith_card", root);
        let root = {
            let q = quake_curtain();
            let card_r = f64::from(swaypplet_tokens::radius("card"));
            assert_eq!(
                card::glass_radius(&q.root),
                Some([0.0, 0.0, card_r, card_r])
            );
            let s = quake_shard(1, "git status", "recent");
            set_quake_shard_active(&s, true);
            q.shards_box.append(&s.root);
            set_quake_prompt(&q, "git st", Some("atus"));
            set_quake_status(&q, QuakeStatus::Running, "Running");
            q.root
        };
        assert_freed("quake_curtain", root);
    });
}
