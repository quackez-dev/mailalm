use super::*;

#[test]
fn typing_moves_the_caret_and_line_feeds_make_paragraphs() {
    let mut ed = Editor::new();
    ed.insert_text("Hello");
    assert_eq!(caret(&ed), at(0, 5));
    ed.insert_text("\nWorld");
    assert_eq!(texts(&ed), ["Hello", "World"]);
    assert_eq!(caret(&ed), at(1, 5));
    // Control characters and direction overrides are not kept; the object character neither.
    ed.insert_text("\u{7}a\u{202e}b\u{fffc}");
    assert_eq!(texts(&ed), ["Hello", "Worldab"]);
    ed.check();
}

#[test]
fn backspace_and_delete_join_paragraphs() {
    let mut ed = editor(&["ab", "cd"]);
    ed.move_to(at(1, 0), false);
    ed.backspace();
    assert_eq!(texts(&ed), ["abcd"]);
    assert_eq!(caret(&ed), at(0, 2));
    ed.enter();
    assert_eq!(texts(&ed), ["ab", "cd"]);
    assert_eq!(caret(&ed), at(1, 0));
    ed.move_to(at(0, 2), false);
    ed.delete();
    assert_eq!(texts(&ed), ["abcd"]);
    assert_eq!(caret(&ed), at(0, 2));
    ed.backspace();
    assert_eq!(texts(&ed), ["acd"]);
    assert_eq!(caret(&ed), at(0, 1));
    ed.check();
}

#[test]
fn an_accent_or_an_emoji_sequence_goes_as_one_character() {
    let mut ed = Editor::new();
    ed.insert_text("e\u{301}👍🏽x");
    ed.move_left(false);
    ed.move_left(false);
    assert_eq!(caret(&ed), at(0, 2), "before the thumb and its skin tone");
    ed.backspace();
    assert_eq!(texts(&ed), ["👍🏽x"]);
    assert_eq!(caret(&ed), at(0, 0));
    ed.delete();
    assert_eq!(texts(&ed), ["x"]);
}

#[test]
fn a_selection_across_paragraphs_is_deleted() {
    let mut ed = editor(&["abc", "def", "ghi"]);
    ed.set_selection(Selection::new(at(2, 1), at(0, 1)));
    assert!(ed.delete_selection());
    assert_eq!(texts(&ed), ["ahi"]);
    assert_eq!(caret(&ed), at(0, 1));
    // Typing replaces a selection.
    ed.set_selection(Selection::new(at(0, 0), at(0, 2)));
    ed.insert_text("Z");
    assert_eq!(texts(&ed), ["Zi"]);
    assert_eq!(caret(&ed), at(0, 1));
    ed.check();
}

#[test]
fn enter_after_a_heading_gives_a_paragraph() {
    let mut ed = editor(&["Title"]);
    ed.toggle_heading(1);
    ed.move_to_end(false);
    ed.enter();
    let d = ed.document();
    assert_eq!(d.paragraphs[0].kind, Kind::Heading(1));
    assert_eq!(d.paragraphs[1].kind, Kind::Normal);
    assert_eq!(caret(&ed), at(1, 0));
    // A heading split in its middle stays a heading on both sides.
    ed.move_to(at(0, 2), false);
    ed.enter();
    assert_eq!(texts(&ed), ["Ti", "tle", ""]);
    assert_eq!(ed.document().paragraphs[1].kind, Kind::Heading(1));
}

#[test]
fn lists_go_on_and_an_empty_item_ends_them() {
    let mut ed = editor(&["one"]);
    ed.move_to_end(false);
    ed.toggle_list(ListKind::Bullets);
    ed.enter();
    ed.insert_text("two");
    ed.enter();
    let kinds: Vec<Kind> = ed.document().paragraphs.iter().map(|p| p.kind.clone()).collect();
    assert_eq!(kinds, [Kind::Bullet, Kind::Bullet, Kind::Bullet]);
    assert_eq!(caret(&ed), at(2, 0));
    // Enter on the empty item: the list ends there.
    ed.enter();
    assert_eq!(ed.document().paragraphs.len(), 3);
    assert_eq!(ed.document().paragraphs[2].kind, Kind::Normal);

    // Nested: an empty nested item goes up one level first.
    ed.toggle_list(ListKind::Bullets);
    assert!(ed.indent());
    assert_eq!(ed.document().paragraphs[2].level, 1);
    ed.enter();
    assert_eq!((ed.document().paragraphs[2].kind.clone(), ed.document().paragraphs[2].level), (Kind::Bullet, 0));
    ed.enter();
    assert_eq!(ed.document().paragraphs[2].kind, Kind::Normal);
    assert!(!ed.indent(), "only list items are indented");
    ed.check();
}

#[test]
fn tab_and_shift_tab_nest_list_items() {
    let mut ed = editor(&["a", "b"]);
    ed.select_all();
    ed.toggle_list(ListKind::Numbers);
    assert!(ed.indent());
    assert!(ed.indent());
    assert!(ed.document().paragraphs.iter().all(|p| p.level == 2 && p.kind == Kind::Numbered));
    assert!(ed.outdent());
    assert!(ed.outdent());
    assert!(ed.outdent(), "from the first level, out of the list");
    assert!(ed.document().paragraphs.iter().all(|p| p.kind == Kind::Normal && p.level == 0));
    // Toggling a list off.
    ed.toggle_list(ListKind::Bullets);
    ed.toggle_list(ListKind::Bullets);
    assert!(ed.document().paragraphs.iter().all(|p| p.kind == Kind::Normal));
}

#[test]
fn list_numbers_restart_after_other_paragraphs() {
    let mut d = doc(&["a", "b", "c", "x", "d"]);
    for i in [0, 1, 2, 4] {
        d.paragraphs[i].kind = Kind::Numbered;
    }
    d.paragraphs[1].level = 1;
    d.normalize();
    assert_eq!(d.list_numbers(), [Some(1), Some(1), Some(2), None, Some(1)]);
}

#[test]
fn marks_toggle_on_a_selection() {
    let mut ed = editor(&["abcd"]);
    ed.set_selection(Selection::new(at(0, 1), at(0, 3)));
    assert!(!ed.mark_active(Mark::Bold));
    ed.toggle_mark(Mark::Bold);
    let runs = &ed.document().paragraphs[0].runs;
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[1].text, "bc");
    assert!(runs[1].format.bold && !runs[0].format.bold && !runs[2].format.bold);
    assert!(ed.mark_active(Mark::Bold));
    // A selection partly bold becomes all bold.
    ed.set_selection(Selection::new(at(0, 0), at(0, 2)));
    assert!(!ed.mark_active(Mark::Bold));
    ed.toggle_mark(Mark::Bold);
    assert_eq!(ed.document().paragraphs[0].runs[0].text, "abc");
    // And off again: one run.
    ed.select_all();
    ed.toggle_mark(Mark::Bold);
    ed.toggle_mark(Mark::Bold);
    assert_eq!(ed.document().paragraphs[0].runs.len(), 1);
    assert!(!ed.document().paragraphs[0].runs[0].format.bold);
    ed.set_color(Some(Color::Blue));
    assert_eq!(ed.document().paragraphs[0].runs[0].format.color, Some(Color::Blue));
    ed.clear_formatting();
    assert_eq!(ed.document().paragraphs[0].runs[0].format, Format::default());
    ed.check();
}

#[test]
fn a_mark_chosen_with_nothing_selected_is_for_the_next_text() {
    let mut ed = Editor::new();
    ed.toggle_mark(Mark::Bold);
    assert!(ed.mark_active(Mark::Bold));
    ed.insert_text("x");
    ed.insert_text("y");
    assert_eq!(ed.document().paragraphs[0].runs, [Run::new("xy", bold())]);
    ed.toggle_mark(Mark::Bold);
    ed.insert_text("z");
    assert_eq!(ed.document().paragraphs[0].runs, [Run::new("xy", bold()), Run::plain("z")]);
    // Moving the caret forgets a choice not used.
    ed.toggle_mark(Mark::Italic);
    ed.move_left(false);
    assert!(!ed.mark_active(Mark::Italic));
}

#[test]
fn undo_and_redo_group_typing() {
    let mut ed = Editor::new();
    for c in ["a", "b", "c"] {
        ed.insert_text(c);
    }
    ed.insert_text(" ");
    ed.insert_text("d");
    assert_eq!(texts(&ed), ["abc d"]);
    assert!(ed.undo());
    assert_eq!(texts(&ed), ["abc"]);
    assert!(ed.undo());
    assert_eq!(texts(&ed), [""]);
    assert!(!ed.undo());
    assert!(ed.redo());
    assert_eq!(texts(&ed), ["abc"]);
    assert_eq!(caret(&ed), at(0, 3));
    assert!(ed.redo());
    assert_eq!(texts(&ed), ["abc d"]);
    assert!(!ed.redo());
    // A new edit after an undo drops the redo.
    ed.undo();
    ed.enter();
    assert!(!ed.can_redo());
    ed.check();
}

#[test]
fn the_undo_history_is_capped() {
    let mut ed = editor(&["abcd"]);
    ed.select_all();
    for _ in 0..MAX_UNDO + 50 {
        ed.toggle_mark(Mark::Italic);
    }
    let mut n = 0;
    while ed.undo() {
        n += 1;
    }
    assert_eq!(n, MAX_UNDO);
}

#[test]
fn nothing_changed_is_not_an_undo_step() {
    let mut ed = editor(&["abc"]);
    ed.indent();
    ed.backspace();
    ed.move_to_end(false);
    ed.delete();
    assert!(!ed.can_undo());
}

#[test]
fn words_are_found_both_ways() {
    let ed = editor(&["hello world, again"]);
    assert_eq!(ed.word_right(at(0, 0)), at(0, 6));
    assert_eq!(ed.word_right(at(0, 6)), at(0, 11));
    assert_eq!(ed.word_right(at(0, 11)), at(0, 13));
    assert_eq!(ed.word_left(at(0, 18)), at(0, 13));
    assert_eq!(ed.word_left(at(0, 13)), at(0, 11));
    assert_eq!(ed.word_left(at(0, 0)), at(0, 0));
    let mut ed = editor(&["one two", "three"]);
    ed.select_word_at(at(0, 5));
    assert_eq!(ed.selection().range(), (at(0, 4), at(0, 7)));
    ed.move_to(at(1, 0), false);
    ed.move_word_left(false);
    assert_eq!(caret(&ed), at(0, 7), "to the end of the paragraph before");
    ed.move_to(at(0, 4), false);
    ed.delete_word_forward();
    assert_eq!(texts(&ed), ["one ", "three"]);
    ed.delete_word_backward();
    assert_eq!(texts(&ed), ["", "three"]);
}

#[test]
fn links_take_only_safe_schemes() {
    assert_eq!(Link::parse("javascript:alert(1)"), None);
    assert_eq!(Link::parse("JavaScript:alert(1)"), None);
    assert_eq!(Link::parse("data:text/html,<script>"), None);
    assert_eq!(Link::parse("vbscript:x"), None);
    assert_eq!(Link::parse("file:///C:/x"), None);
    assert_eq!(Link::parse("http://"), None);
    assert_eq!(Link::parse("https://a b.example"), None);
    assert_eq!(Link::parse("https://x.example/\u{202e}fdp.exe"), None);
    assert_eq!(Link::parse("mailto:"), None);
    assert_eq!(Link::parse(" HTTPS://Example.com/x ").map(|l| l.as_str().to_owned()).as_deref(), Some("https://Example.com/x"));
    assert_eq!(Link::parse("www.example.org").map(|l| l.as_str().to_owned()).as_deref(), Some("https://www.example.org"));
    assert!(Link::parse("mailto:zoe@studio.example").is_some());
    assert!(Link::parse(&format!("https://x.example/{}", "a".repeat(Link::MAX_LEN))).is_none());
}

#[test]
fn links_are_set_extended_and_removed() {
    let mut ed = editor(&["see site now"]);
    let link = Link::parse("https://site.example/").unwrap();
    ed.set_selection(Selection::new(at(0, 4), at(0, 8)));
    assert!(ed.set_link(link.clone()));
    assert_eq!(ed.link_at_caret(), Some(link.clone()));
    ed.move_to(at(0, 6), false);
    assert_eq!(ed.link_at_caret(), Some(link.clone()));
    // Typing right after a link does not extend it.
    ed.move_to(at(0, 8), false);
    ed.insert_text("X");
    let p = &ed.document().paragraphs[0];
    assert_eq!(p.text(), "see siteX now");
    assert_eq!(p.runs[1], Run::new("site", Format { link: Some(link.clone()), ..Format::default() }));
    // With the caret inside, the whole link changes, then goes.
    let other = Link::parse("https://other.example/").unwrap();
    ed.move_to(at(0, 5), false);
    assert!(ed.set_link(other.clone()));
    assert_eq!(ed.document().paragraphs[0].runs[1].format.link, Some(other));
    ed.remove_link();
    assert!(ed.document().paragraphs[0].runs.iter().all(|r| r.format.link.is_none()));
    assert!(!ed.set_link(link.clone()), "no selection and no link at the caret");
    // A link inserted with its text.
    ed.move_to_end(false);
    ed.insert_link(" docs", link.clone());
    assert!(ed.document().paragraphs[0].text().ends_with(" docs"));
    assert_eq!(ed.link_at_caret(), Some(link));
    ed.check();
}

/// A picture pasted from the clipboard (pixels) goes in as PNG at the caret; pixels that don't
/// fit their size, or none, are refused and said.
#[test]
fn a_pasted_picture_goes_in_as_png() {
    let image = InlineImage::from_pixels(3, 2, &[200; 3 * 2 * 4]).unwrap();
    assert_eq!((image.content_type, image.width, image.height), ("image/png", 3, 2));
    assert_eq!(InlineImage::from_pixels(3, 2, &[0; 5]), Err(ImageError::Unsupported));
    assert_eq!(InlineImage::from_pixels(0, 2, &[]), Err(ImageError::Unsupported));
    assert_eq!(InlineImage::from_pixels(20_000, 1, &[]), Err(ImageError::TooManyPixels));
    let mut ed = Editor::new();
    ed.insert_text("Look:");
    ed.paste_image(3, 2, &[200; 3 * 2 * 4]);
    assert_eq!(ed.document().images.len(), 1);
    assert_eq!(ed.take_problem(), None);
    ed.paste_image(3, 2, &[0; 7]);
    assert_eq!(ed.document().images.len(), 1);
    assert_eq!(ed.take_problem(), Some(ImageError::Unsupported));
    assert_eq!(ed.take_problem(), None, "said once");
    ed.check();
}

#[test]
fn pictures_are_checked_by_their_content() {
    let p = InlineImage::new(png(4, 3)).unwrap();
    assert_eq!((p.content_type, p.width, p.height), ("image/png", 4, 3));
    let g = InlineImage::new(gif(5, 6)).unwrap();
    assert_eq!((g.content_type, g.width, g.height), ("image/gif", 5, 6));
    let j = InlineImage::new(jpeg(7, 8)).unwrap();
    assert_eq!((j.content_type, j.width, j.height), ("image/jpeg", 7, 8));
    assert_ne!(p.content_id, g.content_id);
    assert!(is_valid_content_id(&p.content_id));
    assert_eq!(InlineImage::new(b"GIF8".to_vec()), Err(ImageError::Unsupported));
    assert_eq!(InlineImage::new(b"<svg onload=alert(1)>".to_vec()), Err(ImageError::Unsupported));
    assert_eq!(InlineImage::new(png(0, 5)), Err(ImageError::Unsupported));
    assert_eq!(InlineImage::new(png(20_000, 10)), Err(ImageError::TooManyPixels));
    assert_eq!(InlineImage::new(png(10_000, 10_000)), Err(ImageError::TooManyPixels));
    assert_eq!(InlineImage::new(vec![0; MAX_IMAGE_BYTES + 1]), Err(ImageError::TooLarge));
    assert_eq!(InlineImage::with_content_id(png(1, 1), "bad id\"x"), Err(ImageError::BadContentId));
    assert_eq!(InlineImage::with_content_id(png(1, 1), "<ok@x>").map(|i| i.content_id), Ok("ok@x".to_owned()));
    // A JPEG cut before its frame header.
    let mut cut = jpeg(7, 8);
    cut.truncate(22);
    assert_eq!(InlineImage::new(cut), Err(ImageError::Unsupported));
    assert!(format!("{p:?}").len() < 200, "Debug leaves the content out");
}

#[test]
fn a_picture_goes_in_a_paragraph_of_its_own() {
    let mut ed = editor(&["abcd"]);
    ed.move_to(at(0, 2), false);
    ed.insert_image(InlineImage::new(png(2, 2)).unwrap()).unwrap();
    assert_eq!(texts(&ed), ["ab", "\u{fffc}", "cd"]);
    assert!(ed.document().paragraphs[1].kind.is_image());
    assert_eq!(ed.document().images.len(), 1);
    assert_eq!(caret(&ed), at(2, 0));
    ed.check();
    // Backspace after it removes it (and its bytes).
    ed.backspace();
    assert_eq!(texts(&ed), ["ab", "cd"]);
    assert!(ed.document().images.is_empty());
    assert_eq!(caret(&ed), at(1, 0));

    // At the end of the text: an empty paragraph follows for the caret.
    let mut ed = editor(&["ab"]);
    ed.move_to_end(false);
    ed.insert_image(InlineImage::new(png(2, 2)).unwrap()).unwrap();
    assert_eq!(texts(&ed), ["ab", "\u{fffc}", ""]);
    assert_eq!(caret(&ed), at(2, 0));
    // Typing before the picture makes a paragraph before it.
    ed.move_to(at(1, 0), false);
    ed.insert_text("x");
    assert_eq!(texts(&ed), ["ab", "x", "\u{fffc}", ""]);
    assert_eq!(caret(&ed), at(1, 1));
    // Enter after the picture makes a paragraph after it.
    ed.move_to(at(2, 1), false);
    ed.enter();
    assert_eq!(texts(&ed), ["ab", "x", "\u{fffc}", "", ""]);
    assert_eq!(caret(&ed), at(3, 0));
    ed.check();

    // A selection over a picture deletes it, and the text around joins.
    let mut ed = editor(&["abcd"]);
    ed.move_to(at(0, 2), false);
    ed.insert_image(InlineImage::new(png(2, 2)).unwrap()).unwrap();
    ed.set_selection(Selection::new(at(0, 1), at(2, 1)));
    ed.delete_selection();
    assert_eq!(texts(&ed), ["ad"]);
    assert!(ed.document().images.is_empty());
    ed.check();
}

#[test]
fn a_message_holds_a_limited_number_of_pictures() {
    let mut ed = Editor::new();
    for _ in 0..MAX_IMAGES {
        ed.insert_image(InlineImage::new(png(1, 1)).unwrap()).unwrap();
    }
    assert_eq!(ed.insert_image(InlineImage::new(png(1, 1)).unwrap()), Err(ImageError::TooMany));
    assert_eq!(ed.document().images.len(), MAX_IMAGES);
    ed.check();
}

/// A document of one picture paragraph (`width` chosen) under `content_id`, then a line.
fn picture_doc(content_id: &str, bytes: Vec<u8>, width: Option<u32>) -> Document {
    let image = InlineImage::with_content_id(bytes, content_id).unwrap();
    let mut p = Paragraph::image(content_id);
    p.width = width;
    Document::from_parts(vec![p, Paragraph::new(vec![Run::plain("Alex")])], vec![image])
}

/// The picture the paragraph `para` shows.
fn shown(ed: &Editor, para: usize) -> InlineImage {
    let Kind::Image(id) = &ed.document().paragraphs[para].kind else { panic!("no picture in {para}") };
    ed.document().image(id).unwrap().clone()
}

/// A signature's or a template's picture whose content id the message already gives another
/// picture (one quoted from a message, another account's signature) comes in under a new id;
/// the same picture is shared, sent once; its chosen width comes with it.
#[test]
fn pictures_brought_in_never_take_another_ones_content_id() {
    // The message quotes a picture named "logo@example.com".
    let quoted = picture_doc("logo@example.com", png(40, 20), None).quoted();
    let mut ed = Editor::from_document(quoted);
    ed.set_signature(Some(&picture_doc("logo@example.com", png(80, 30), Some(50))));
    ed.check();
    let pictures: Vec<usize> = ed.document().paragraphs.iter().enumerate().filter(|(_, p)| p.kind.is_image()).map(|(i, _)| i).collect();
    assert_eq!(pictures.len(), 2);
    let (a, b) = (shown(&ed, pictures[0]), shown(&ed, pictures[1]));
    assert_ne!(a.content_id, b.content_id, "two pictures, two content ids");
    let signature = if ed.document().paragraphs[pictures[0]].signature { pictures[0] } else { pictures[1] };
    assert_eq!((shown(&ed, signature).width, ed.document().paragraphs[signature].width), (80, Some(50)));
    assert_eq!(ed.document().images.len(), 2);
    assert!(ed.take_problem().is_none());

    // The same picture again (a template with the logo the message shows): shared.
    let same = picture_doc("logo@example.com", png(40, 20), None);
    ed.move_to(at(0, 0), false);
    ed.insert_document(&same);
    ed.check();
    assert_eq!(ed.document().images.len(), 2, "the same picture is not added twice");
    // A template with another picture under that id: renamed, its paragraphs following.
    let other = picture_doc("logo@example.com", gif(10, 10), None);
    ed.move_to(at(0, 0), false);
    ed.insert_document(&other);
    ed.check();
    assert_eq!(ed.document().images.len(), 3);
    assert!(ed.document().images.iter().any(|i| i.content_type == "image/gif" && i.content_id != "logo@example.com"));
    let body = html_body(ed.document());
    assert_eq!(body.images.len(), 3, "each picture its own part");
}

/// A signature whose pictures don't fit in the message any more comes without them, and says so.
#[test]
fn a_signatures_pictures_stay_within_the_messages_limits() {
    let mut ed = Editor::new();
    for _ in 0..MAX_IMAGES {
        ed.insert_image(InlineImage::new(png(1, 1)).unwrap()).unwrap();
    }
    ed.set_signature(Some(&picture_doc("sig@example.com", png(3, 3), None)));
    ed.check();
    assert_eq!(ed.document().images.len(), MAX_IMAGES);
    assert!(ed.document().paragraphs.iter().any(|p| p.signature && p.text() == "Alex"), "its text comes in");
    assert_eq!(ed.take_problem(), Some(ImageError::TooMany));
}

/// A picture's width is kept narrower than the picture itself (its own width otherwise) and no
/// narrower than the minimum; its height follows its proportions.
#[test]
fn a_pictures_width_stays_within_its_own_and_the_minimum() {
    let p = InlineImage::new(png(640, 360)).unwrap();
    assert_eq!(p.fit_width(320), Some(320));
    assert_eq!(p.fit_width(639), Some(639));
    assert_eq!(p.fit_width(640), None, "its own width");
    assert_eq!(p.fit_width(10_000), None);
    assert_eq!(p.fit_width(0), None);
    assert_eq!(p.fit_width(3), Some(MIN_PICTURE_WIDTH));
    assert_eq!(p.height_at(320), 180);
    assert_eq!(p.height_at(MIN_PICTURE_WIDTH), 9);
    assert_eq!(p.height_at(100), 56, "rounded");
    let tiny = InlineImage::new(png(12, 12)).unwrap();
    assert_eq!(tiny.fit_width(6), None, "too narrow to be made narrower");
    let thin = InlineImage::new(png(3000, 1)).unwrap();
    assert_eq!(thin.height_at(MIN_PICTURE_WIDTH), 1, "never 0 high");

    // The document keeps only widths a picture can take, and only on pictures.
    let mut wide = Paragraph::image("p@x");
    wide.width = Some(99_999);
    let mut narrow = Paragraph::image("p@x");
    narrow.width = Some(1);
    let mut text = Paragraph::new(vec![Run::plain("a")]);
    text.width = Some(10);
    let d = Document::from_parts(vec![wide, narrow, text], vec![InlineImage::with_content_id(png(640, 360), "p@x").unwrap()]);
    let widths: Vec<Option<u32>> = d.paragraphs.iter().map(|p| p.width).collect();
    assert_eq!(widths, [None, Some(MIN_PICTURE_WIDTH), None]);
}

/// A picture clicked is selected alone; its width changes as one undo step, and stays with it
/// when it is copied.
#[test]
fn a_picture_is_resized_as_one_undo_step() {
    let mut ed = editor(&["ab"]);
    ed.move_to_end(false);
    ed.insert_image(InlineImage::with_content_id(png(400, 200), "pic@x").unwrap()).unwrap();
    assert_eq!(texts(&ed), ["ab", "\u{fffc}", ""]);
    assert_eq!(ed.selected_picture(), None, "a caret is not a picture selected");
    ed.set_selection(Selection::new(at(1, 0), at(1, 1)));
    assert_eq!(ed.selected_picture(), Some(1));
    ed.set_selection(Selection::new(at(1, 1), at(1, 0)));
    assert_eq!(ed.selected_picture(), Some(1), "either way");

    assert!(ed.set_picture_width(1, Some(200)));
    assert_eq!(ed.document().paragraphs[1].width, Some(200));
    assert_eq!(ed.selected_picture(), Some(1), "it stays selected");
    assert!(!ed.set_picture_width(1, Some(200)), "the same width is no step");
    ed.check();
    assert!(ed.undo());
    assert_eq!(ed.document().paragraphs[1].width, None);
    assert!(ed.redo());
    assert_eq!(ed.document().paragraphs[1].width, Some(200));

    // Never wider than itself (its own width), never narrower than the minimum.
    assert!(ed.set_picture_width(1, Some(5000)));
    assert_eq!(ed.document().paragraphs[1].width, None);
    assert!(ed.set_picture_width(1, Some(3)));
    assert_eq!(ed.document().paragraphs[1].width, Some(MIN_PICTURE_WIDTH));
    // Only a picture has a width.
    assert!(!ed.set_picture_width(0, Some(10)));
    assert!(!ed.set_picture_width(9, Some(10)));
    assert_eq!(ed.document().paragraphs[0].width, None);
    ed.check();

    // Copied and pasted, it keeps its width.
    ed.set_selection(Selection::new(at(1, 0), at(1, 1)));
    let copied = ed.copy().unwrap();
    ed.move_to_end(false);
    ed.paste_text(&copied);
    let widths: Vec<Option<u32>> = ed.document().paragraphs.iter().filter(|p| p.kind.is_image()).map(|p| p.width).collect();
    assert_eq!(widths, [Some(MIN_PICTURE_WIDTH), Some(MIN_PICTURE_WIDTH)]);
    // Typing over a picture selected replaces it.
    ed.set_selection(Selection::new(at(1, 0), at(1, 1)));
    ed.insert_text("x");
    assert_eq!(ed.document().paragraphs[1].kind, Kind::Normal);
    assert_eq!(ed.document().paragraphs[1].width, None);
    ed.check();
}

/// Pseudo-random bytes (a picture that compresses badly, as a photo does).
fn noise(n: usize) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

/// What is sent: a picture made smaller goes resampled to its width, in its own format, lighter
/// and under the same content id; a draft keeps it whole; a GIF, or a picture shown somewhere at
/// its own width, goes as it is.
#[test]
fn a_picture_made_smaller_is_sent_resampled() {
    let png = InlineImage::from_pixels(200, 100, &noise(200 * 100 * 4)).unwrap();
    let scaled = png.scaled_to(50).unwrap();
    assert_eq!((scaled.content_type, scaled.width, scaled.height), ("image/png", 50, 25));
    assert_eq!(scaled.content_id, png.content_id);
    assert!(scaled.bytes.len() < png.bytes.len());
    assert!(png.scaled_to(200).is_none(), "not narrower: as it is");

    let mut jpeg_bytes = Vec::new();
    ::image::ImageEncoder::write_image(
        ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_bytes, 95),
        &noise(200 * 100 * 3),
        200,
        100,
        ::image::ExtendedColorType::Rgb8,
    )
    .unwrap();
    let jpeg = InlineImage::with_content_id(jpeg_bytes, "photo@x").unwrap();
    let small = jpeg.scaled_to(80).unwrap();
    assert_eq!((small.content_type, small.width, small.height, small.content_id.as_str()), ("image/jpeg", 80, 40, "photo@x"));
    assert!(small.bytes.len() < jpeg.bytes.len());

    let anim = InlineImage::with_content_id(gif(200, 100), "anim@x").unwrap();
    assert!(anim.scaled_to(50).is_none(), "a GIF keeps its frames");

    let mut half = Paragraph::image(&png.content_id);
    half.width = Some(100);
    let mut gif_small = Paragraph::image("anim@x");
    gif_small.width = Some(50);
    let d = Document::from_parts(vec![half.clone(), Paragraph::new(vec![Run::plain("text")]), gif_small], vec![png.clone(), anim.clone()]);
    let draft = html_body(&d);
    assert_eq!(draft.images[0].bytes, png.bytes.to_vec(), "a draft keeps it whole");
    let sent = html_body_to_send(&d);
    assert_eq!(sent.html, draft.html);
    assert_eq!(sent.images.len(), 2);
    let back = InlineImage::with_content_id(sent.images[0].bytes.clone(), &sent.images[0].content_id).unwrap();
    assert_eq!((back.content_type, back.width, back.height), ("image/png", 100, 50));
    assert_eq!(sent.images[1].bytes, anim.bytes.to_vec(), "a GIF goes as it is");

    // Shown twice: the wider wins; at its own width once, it goes whole.
    let mut quarter = Paragraph::image(&png.content_id);
    quarter.width = Some(50);
    let twice = Document::from_parts(vec![quarter.clone(), half.clone()], vec![png.clone()]);
    let sent = html_body_to_send(&twice);
    assert_eq!(sent.images.len(), 1);
    assert_eq!(InlineImage::with_content_id(sent.images[0].bytes.clone(), "x@x").unwrap().width, 100);
    let whole = Document::from_parts(vec![quarter, Paragraph::image(&png.content_id)], vec![png.clone()]);
    assert_eq!(html_body_to_send(&whole).images[0].bytes, png.bytes.to_vec());
}

#[test]
fn copy_and_paste_keep_the_formatting_inside_the_editor() {
    let mut ed = editor(&["plain bold"]);
    ed.set_selection(Selection::new(at(0, 6), at(0, 10)));
    ed.toggle_mark(Mark::Bold);
    assert_eq!(ed.copy().as_deref(), Some("bold"));
    ed.move_to_end(false);
    ed.paste_text("bold");
    assert_eq!(ed.document().paragraphs[0].runs, [Run::plain("plain "), Run::new("boldbold", bold())]);
    assert_eq!(caret(&ed), at(0, 14));
    // Other text is pasted as plain text, line by line.
    ed.paste_text("x\r\ny");
    assert_eq!(texts(&ed), ["plain boldboldx", "y"]);
    // Cut.
    ed.set_selection(Selection::new(at(0, 0), at(1, 0)));
    assert_eq!(ed.cut().as_deref(), Some("plain boldboldx\n"));
    assert_eq!(texts(&ed), ["y"]);
    ed.check();
}

#[test]
fn pasted_html_is_imported_at_the_caret() {
    let mut ed = editor(&["start end"]);
    ed.move_to(at(0, 6), false);
    ed.paste_html("<b>bold</b><p>second</p><script>x()</script>", &[]);
    assert_eq!(texts(&ed), ["start bold", "secondend"]);
    assert!(ed.document().paragraphs[0].runs.iter().any(|r| r.text == "bold" && r.format.bold));
    assert_eq!(caret(&ed), at(1, 6));
    ed.check();
}

#[test]
fn the_signature_is_replaced_where_it_is() {
    let mut ed = editor(&["Hi", "", "> quoted"]);
    ed.set_signature(Some(&doc(&["--", "Alex"])));
    assert_eq!(texts(&ed), ["Hi", "", "> quoted", "--", "Alex"]);
    assert!(ed.document().paragraphs[3].signature && ed.document().paragraphs[4].signature);
    // Moved before the quote, then replaced in place.
    let mut d = ed.document().clone();
    let sig: Vec<Paragraph> = d.paragraphs.drain(3..).collect();
    d.paragraphs.splice(1..1, sig);
    ed.set_document(d);
    ed.set_signature(Some(&doc(&["Bob"])));
    assert_eq!(texts(&ed), ["Hi", "Bob", "", "> quoted"]);
    ed.set_signature(None);
    assert_eq!(texts(&ed), ["Hi", "", "> quoted"]);
    // Enter in the signature stays in it.
    ed.set_signature(Some(&doc(&["Bob"])));
    ed.move_to(at(3, 3), false);
    ed.enter();
    assert!(ed.document().paragraphs[4].signature);
    ed.check();
}

#[test]
fn quotes_toggle_and_end_like_lists() {
    let mut ed = editor(&["x", "y"]);
    ed.move_to(at(1, 0), false);
    ed.toggle_quote();
    assert_eq!(ed.document().paragraphs[1].quote, 1);
    // Backspace at the start of a quote takes the quote off before joining.
    ed.backspace();
    assert_eq!(ed.document().paragraphs[1].quote, 0);
    ed.backspace();
    assert_eq!(texts(&ed), ["xy"]);
    // Enter on an empty quoted paragraph takes it out of the quote.
    let mut ed = editor(&[""]);
    ed.toggle_quote();
    ed.enter();
    assert_eq!(ed.document().paragraphs.len(), 1);
    assert_eq!(ed.document().paragraphs[0].quote, 0);
    // Backspace at the start of a list item makes it a paragraph.
    let mut ed = editor(&["a"]);
    ed.toggle_list(ListKind::Bullets);
    ed.backspace();
    assert_eq!(ed.document().paragraphs[0].kind, Kind::Normal);
}

/// A small deterministic random source.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap()
    }

    fn below(&mut self, n: usize) -> usize {
        self.next() % n.max(1)
    }

    fn pos(&mut self, ed: &Editor) -> Pos {
        let d = ed.document();
        let para = self.below(d.paragraphs.len());
        Pos::new(para, self.below(d.paragraph_len(para) + 1))
    }
}

#[test]
fn random_edits_keep_the_document_valid_and_undo_back_to_the_start() {
    const TEXTS: [&str; 10] = ["a", "é", "🍎", "e\u{301}", " ", "word", "x\ny", "\t", "👍🏽", "\n"];
    for seed in 0..12u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1));
        let mut start = doc(&["First line", "Second", "", "Third one"]);
        start.paragraphs[1].kind = Kind::Bullet;
        start.paragraphs[3].quote = 1;
        start.normalize();
        let mut ed = Editor::from_document(start.clone());
        for step in 0..120 {
            match rng.below(24) {
                0..=4 => ed.insert_text(TEXTS[rng.below(TEXTS.len())]),
                5 => ed.backspace(),
                6 => ed.delete(),
                7 => ed.enter(),
                8 => {
                    let (a, b) = (rng.pos(&ed), rng.pos(&ed));
                    ed.set_selection(Selection::new(a, b));
                }
                9 => {
                    let p = rng.pos(&ed);
                    ed.move_to(p, rng.below(2) == 0);
                }
                10 => ed.move_left(rng.below(2) == 0),
                11 => ed.move_word_right(rng.below(2) == 0),
                12 => ed.toggle_mark([Mark::Bold, Mark::Italic, Mark::Underline, Mark::Strike][rng.below(4)]),
                13 => ed.toggle_list(if rng.below(2) == 0 { ListKind::Bullets } else { ListKind::Numbers }),
                14 => {
                    if rng.below(2) == 0 {
                        ed.indent();
                    } else {
                        ed.outdent();
                    }
                }
                15 => ed.toggle_quote(),
                16 => {
                    let _ = ed.insert_image(InlineImage::new(png(3, 3)).unwrap());
                }
                17 => ed.delete_word_backward(),
                18 => {
                    if let Some(text) = ed.copy() {
                        let p = rng.pos(&ed);
                        ed.move_to(p, false);
                        ed.paste_text(&text);
                    }
                }
                19 => {
                    if !ed.selection().is_empty() {
                        ed.set_link(Link::parse("https://x.example/").unwrap());
                    } else {
                        ed.remove_link();
                    }
                }
                20 => {
                    let map = ed.text_map();
                    let (a, b) = (rng.below(map.text.len() + 1), rng.below(map.text.len() + 1));
                    let _ = ed.replace_text(a.min(b)..a.max(b), "fix");
                }
                21 => ed.set_color(Some(Color::ALL[rng.below(Color::ALL.len())])),
                22 => {
                    ed.undo();
                }
                _ => {
                    ed.redo();
                }
            }
            ed.check();
            let map = ed.text_map();
            for (i, p) in ed.document().paragraphs.iter().enumerate() {
                let byte = map.byte(at(i, 0)).unwrap_or_else(|| panic!("seed {seed} step {step}: no byte for paragraph {i}"));
                if !p.kind.is_image() {
                    assert_eq!(map.pos(byte), Some(at(i, 0)), "seed {seed} step {step}");
                    assert_eq!(map.byte(at(i, p.len())).and_then(|b| map.pos(b)), Some(at(i, p.len())), "seed {seed} step {step}");
                }
            }
            // Exporting never fails, whatever the document.
            let _ = to_html(ed.document());
            let _ = plain_text(ed.document());
        }
        while ed.undo() {}
        assert_eq!(ed.document(), &start, "seed {seed}: undo all the way gives the start back");
    }
}

/// A new signature goes above a reply's quoted text and its attribution line, the first two
/// lines staying above it; with nothing quoted, at the end.
#[test]
fn a_new_signature_goes_above_the_quote() {
    let mut d = doc(&["", "", "", "On Monday, Zoe wrote:", "a", "b"]);
    for p in d.paragraphs.iter_mut().skip(4) {
        p.quote = 1;
    }
    assert_eq!(signature_slot(&d), 2);
    let mut ed = Editor::from_document(d);
    ed.set_signature(Some(&doc(&["Alex", "Videotron"])));
    assert_eq!(texts(&ed), ["", "", "Alex", "Videotron", "", "On Monday, Zoe wrote:", "a", "b"]);
    assert!(ed.document().paragraphs[2].signature && ed.document().paragraphs[3].signature && !ed.document().paragraphs[4].signature);
    // Switched to another account's: in the same place.
    ed.set_signature(Some(&doc(&["Bob"])));
    assert_eq!(texts(&ed), ["", "", "Bob", "", "On Monday, Zoe wrote:", "a", "b"]);
    // A forward's quote without an attribution line; text typed above it stays above.
    let mut d = doc(&["Hello", "", "From: Zoe", "Hi"]);
    for p in d.paragraphs.iter_mut().skip(2) {
        p.quote = 1;
    }
    assert_eq!(signature_slot(&d), 2);
    assert_eq!(signature_slot(&doc(&["Hi", "there", "you"])), 3);
    ed.check();
}

/// What a reader sees of a link: its target and all the text that carries it.
#[test]
fn the_link_under_a_character() {
    let site = Format { link: Link::parse("https://bank.example/"), ..Format::default() };
    let bold_site = Format { bold: true, ..site.clone() };
    let other = Format { link: Link::parse("https://other.example/"), ..Format::default() };
    let d = Document::from_parts(
        vec![Paragraph::new(vec![Run::plain("see "), Run::new("my ", site.clone()), Run::new("bank", bold_site), Run::new("x", other), Run::plain(" ok")])],
        Vec::new(),
    );
    let ed = Editor::from_document(d);
    let (link, text) = ed.link_at(at(0, 8)).unwrap();
    assert_eq!((link.as_str(), text.as_str()), ("https://bank.example/", "my bank"));
    assert_eq!(ed.link_at(at(0, 4)).map(|(_, t)| t).as_deref(), Some("my bank"));
    assert_eq!(ed.link_at(at(0, 11)).map(|(l, t)| (l.as_str().to_owned(), t)), Some(("https://other.example/".to_owned(), "x".to_owned())));
    assert_eq!(ed.link_at(at(0, 2)), None, "plain text");
    assert_eq!(ed.link_at(at(0, 99)), None);
    assert_eq!(ed.link_at(at(3, 0)), None);
}

#[test]
fn an_items_later_blocks_keep_its_numbers_going() {
    let mut d = doc(&["a", "under a", "b", "x", "c"]);
    for i in [0, 2, 4] {
        d.paragraphs[i].kind = Kind::Numbered;
    }
    d.paragraphs[1].continued = true;
    d.paragraphs[4].number = Some(7);
    d.normalize();
    assert_eq!(d.list_numbers(), [Some(1), None, Some(2), None, Some(7)]);
    let mut ed = Editor::from_document(d);
    // Enter in a later block: another later block; on an empty one, out of the list.
    ed.move_to(at(1, 7), false);
    ed.enter();
    assert!(ed.document().paragraphs[2].continued);
    ed.enter();
    assert!(!ed.document().paragraphs[2].continued && ed.document().paragraphs[2].level == 0);
    ed.check();
    // An item split keeps its number; the new one counts on.
    let mut ed = Editor::from_document(ed.document().clone());
    let last = ed.document().paragraphs.len() - 1;
    ed.move_to(at(last, 1), false);
    ed.enter();
    assert_eq!(ed.document().list_numbers().into_iter().rev().take(2).collect::<Vec<_>>(), [Some(8), Some(7)]);
    // Made a list item, a later block is one no more.
    ed.move_to(at(1, 0), false);
    ed.toggle_list(ListKind::Bullets);
    assert!(!ed.document().paragraphs[1].continued && ed.document().paragraphs[1].kind == Kind::Bullet);
    ed.check();
}
