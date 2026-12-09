//! The pictures of the signatures and templates, kept beside the settings: one folder per account
//! (`%APPDATA%\MailALM\writing-pictures\<account id>`), a file per picture, named by its content
//! id (`p-<content id>.pic`, the picture's own bytes). The HTML kept in the settings names them
//! (`<img src="cid:…">`), as a message's HTML names its pictures; a picture shown by the
//! signature and a template is kept once.
//!
//! A content id is kept as a file name only when it can be one as it is on every disk: lower-case
//! letters, digits and `._-@` ([`file_safe`]); any other picture gets a new content id (MailALM's
//! own are such) before it is kept ([`super::Writing::with_pictures_of`]).
//!
//! The files are read as the pictures of a message are taken (they are not trusted): PNG, JPEG or
//! GIF recognised by their content, at most [`MAX_IMAGE_BYTES`] each and of
//! [`MAX_IMAGE_SIDE`](mailalm_compose::MAX_IMAGE_SIDE) pixels a side, and at most [`MAX_IMAGES`]
//! pictures and [`MAX_IMAGES_BYTES`] for each signature or template. A file that isn't such a
//! picture is left out, its picture missing from the signature or template.
//!
//! Each file is written whole beside its place, then renamed over it
//! ([`mailalm_store::write_atomic`]), before the settings that name it; the files no longer named
//! are deleted after the settings are saved ([`prune`]), so that the settings on the disk never
//! name a picture that is gone.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use mailalm_compose::{InlineImage, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_IMAGES_BYTES, is_valid_content_id};
use mailalm_model::AccountId;

use super::Writing;

/// The longest content id kept as a file name.
const MAX_FILE_ID: usize = 120;

/// Whether a content id can be a file name as it is: MailALM's own (`img…@mailalm`) can; one
/// with capitals (two ids would be the same file on Windows) or other characters cannot.
pub fn file_safe(id: &str) -> bool {
    is_valid_content_id(id) && id.len() <= MAX_FILE_ID && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-@".contains(&b))
}

/// The folder of an account's pictures.
fn folder(base: &Path, account: AccountId) -> PathBuf {
    base.join(account.0.to_string())
}

/// The name of a picture's file (`p-` first: an id named as a Windows device, `con`, is still a
/// file name).
fn file_name(id: &str) -> String {
    format!("p-{id}.pic")
}

/// The content ids of the pictures the editor's HTML shows (`<img src="cid:…">`), each once, in
/// order; only those that can name a file.
pub fn picture_ids(html: &str) -> Vec<String> {
    const SRC: &str = "src=\"cid:";
    let mut ids: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(SRC) {
        rest = rest.get(at + SRC.len()..).unwrap_or("");
        let end = rest.find('"').unwrap_or(rest.len());
        let id = rest.get(..end).unwrap_or("");
        if file_safe(id) && !ids.iter().any(|i| i == id) {
            ids.push(id.to_owned());
        }
        rest = rest.get(end..).unwrap_or("");
    }
    ids
}

/// The pictures of `pool` an HTML shows, in order, within a message's limits: those a signature
/// or a template is opened or put in a message with.
pub fn shown_in(html: &str, pool: &[InlineImage]) -> Vec<InlineImage> {
    let mut out: Vec<InlineImage> = Vec::new();
    let mut total = 0usize;
    for id in picture_ids(html) {
        let Some(image) = pool.iter().find(|i| i.content_id == id) else { continue };
        if out.len() >= MAX_IMAGES || total + image.bytes.len() > MAX_IMAGES_BYTES {
            continue;
        }
        total += image.bytes.len();
        out.push(image.clone());
    }
    out
}

/// A picture's file, read as a picture pasted is taken: `None` when it is missing, not a plain
/// file, larger than [`MAX_IMAGE_BYTES`], or not a PNG, JPEG or GIF within the size limits.
fn read_picture(path: &Path, id: &str) -> Option<InlineImage> {
    // A link is not followed: the folder holds only the files MailALM wrote.
    let meta = fs::symlink_metadata(path).ok()?;
    let max = MAX_IMAGE_BYTES as u64;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    InlineImage::with_content_id(bytes, id).ok()
}

/// The pictures of an account's signature and templates, read from `base`, and how many it
/// names could not be read (missing, damaged, not a picture, or past a signature's or
/// template's limits).
pub fn load(base: &Path, w: &Writing) -> (Vec<InlineImage>, usize) {
    let dir = folder(base, w.account);
    let mut pictures: Vec<InlineImage> = Vec::new();
    let mut unread = 0usize;
    for html in w.htmls() {
        let (mut count, mut total) = (0usize, 0usize);
        for id in picture_ids(html) {
            let image = match pictures.iter().find(|i| i.content_id == id) {
                Some(i) => i.clone(),
                None => match read_picture(&dir.join(file_name(&id)), &id) {
                    Some(i) => i,
                    None => {
                        unread += 1;
                        continue;
                    }
                },
            };
            if count >= MAX_IMAGES || total + image.bytes.len() > MAX_IMAGES_BYTES {
                unread += 1;
                continue;
            }
            count += 1;
            total += image.bytes.len();
            if !pictures.iter().any(|i| i.content_id == image.content_id) {
                pictures.push(image);
            }
        }
    }
    (pictures, unread)
}

/// Writes the account's pictures not on the disk yet (a file of the same length there is the same
/// picture: a content id names one picture only), each whole before it takes its name.
pub fn write(base: &Path, w: &Writing) -> io::Result<()> {
    if w.pictures.is_empty() {
        return Ok(());
    }
    let dir = folder(base, w.account);
    fs::create_dir_all(&dir)?;
    for image in &w.pictures {
        if !file_safe(&image.content_id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a picture's content id cannot name a file"));
        }
        let path = dir.join(file_name(&image.content_id));
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == image.bytes.len() as u64) {
            continue;
        }
        mailalm_store::write_atomic(&path, &image.bytes)?;
    }
    Ok(())
}

/// Deletes the files of the account's folder that its signature and templates no longer show (a
/// picture taken out, a template deleted), and the files a write cut short left; the folder
/// itself when nothing is left in it. Only after the settings that no longer name them are saved.
pub fn prune(base: &Path, w: &Writing) -> io::Result<()> {
    let dir = folder(base, w.account);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let keep: Vec<String> = w.shown_ids().iter().map(|id| file_name(id)).collect();
    let mut left = 0usize;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let ours = name.to_str().filter(|n| n.starts_with("p-") && (n.ends_with(".pic") || n.ends_with(".tmp")));
        match ours {
            Some(n) if !keep.iter().any(|k| k == n) => fs::remove_file(entry.path())?,
            _ => left += 1,
        }
    }
    if left == 0 {
        // Another program's file put there in the meantime keeps it: no matter.
        let _ = fs::remove_dir(&dir);
    }
    Ok(())
}

/// Deletes an account's pictures (the account removed, its settings saved without it).
pub fn remove_account(base: &Path, account: AccountId) -> io::Result<()> {
    match fs::remove_dir_all(folder(base, account)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use mailalm_compose::{Document, Kind, Paragraph, Run, to_html};

    use super::super::Template;
    use super::*;

    /// A PNG header of `w` x `h` with `extra` bytes after it (enough for the checks, not for
    /// decoding).
    fn png(w: u32, h: u32, extra: usize) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        v.extend(w.to_be_bytes());
        v.extend(h.to_be_bytes());
        v.extend([8, 6, 0, 0, 0]);
        v.extend(std::iter::repeat_n(0u8, extra));
        v
    }

    /// A fresh folder for one test.
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mailalm-writing-pictures-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// A document of a line, then a picture paragraph for each of `pictures` (at `width`).
    fn doc_with(text: &str, pictures: &[(&InlineImage, Option<u32>)]) -> Document {
        let mut paragraphs = vec![Paragraph::new(vec![Run::plain(text)])];
        for (image, width) in pictures {
            let mut p = Paragraph::image(&image.content_id);
            p.width = *width;
            paragraphs.push(p);
        }
        Document::from_parts(paragraphs, pictures.iter().map(|(i, _)| (*i).clone()).collect())
    }

    /// The pictures (content id, width chosen) a document shows, in order.
    fn shown(doc: &Document) -> Vec<(String, Option<u32>)> {
        doc.paragraphs.iter().filter_map(|p| if let Kind::Image(id) = &p.kind { Some((id.clone(), p.width)) } else { None }).collect()
    }

    /// Saves `doc` as the signature (`None`) or as template `Some(i)` of `w`, as the settings
    /// page does: its pictures under the account's ids, the files written.
    fn save(base: &Path, w: &mut Writing, doc: &Document, template: Option<usize>) {
        let (doc, pool) = w.with_pictures_of(doc);
        let html = to_html(&doc);
        match template.and_then(|i| w.templates.get_mut(i)) {
            Some(t) => t.html = html,
            None if template.is_some() => w.templates.push(Template { name: "Invoice".into(), subject: String::new(), html }),
            None => w.signature = html,
        }
        w.pictures = pool;
        w.drop_unused_pictures();
        write(base, w).expect("written");
    }

    /// A signature's and a template's pictures come back as they were saved, with their chosen
    /// widths; a picture both show is kept once; a content id that can't name a file is given a
    /// new one.
    #[test]
    fn pictures_are_kept_and_read_back() {
        let base = temp("round-trip");
        let logo = InlineImage::with_content_id(png(200, 100, 0), "img0123456789abcdef.1@mailalm").expect("a picture");
        let photo = InlineImage::with_content_id(png(40, 40, 3), "Image001.PNG@01DA0000.00000000").expect("a picture");
        let mut w = Writing::new(AccountId(3));
        save(&base, &mut w, &doc_with("Alex", &[(&logo, Some(120))]), None);
        save(&base, &mut w, &doc_with("Here it is.", &[(&logo, None), (&photo, None)]), Some(0));
        assert_eq!(w.pictures.len(), 2, "the logo once");
        assert!(w.pictures.iter().all(|p| file_safe(&p.content_id)));
        assert!(!w.pictures.iter().any(|p| p.content_id == photo.content_id), "a capital letter: a new id");

        // MailALM started again: the settings read, then the pictures.
        let json = serde_json::to_string(&w).expect("written");
        let mut back: Writing = serde_json::from_str(&json).expect("read");
        assert!(back.pictures.is_empty(), "not in the settings file");
        let (pictures, unread) = load(&base, &back);
        assert_eq!(unread, 0);
        back.pictures = pictures;
        assert_eq!(back.pictures.len(), 2);
        let sig = back.signature_document().expect("a signature");
        assert_eq!(shown(&sig), [(logo.content_id.clone(), Some(120))]);
        assert_eq!(sig.image(&logo.content_id), Some(&logo));
        let tpl = back.template_document(&back.templates[0]);
        let ids = shown(&tpl);
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], (logo.content_id.clone(), None));
        assert_eq!(tpl.image(&ids[1].0).map(|i| i.bytes.clone()), Some(photo.bytes.clone()));
        let _ = fs::remove_dir_all(&base);
    }

    /// An HTML showing the pictures `ids`, as the editor writes it.
    fn html_showing(ids: &[&str]) -> String {
        ids.iter().map(|id| format!("<p><img src=\"cid:{id}\" alt=\"\"></p>")).collect()
    }

    /// The files are not trusted: one too large, one that isn't a picture, one missing, and the
    /// pictures past a signature's limits are left out, and said.
    #[test]
    fn files_are_checked_as_they_are_read() {
        let base = temp("limits");
        let dir = folder(&base, AccountId(1));
        fs::create_dir_all(&dir).expect("made");
        let good = "img0000000000000001.1@mailalm";
        let large = "img0000000000000002.2@mailalm";
        let text = "img0000000000000003.3@mailalm";
        let missing = "img0000000000000004.4@mailalm";
        fs::write(dir.join(file_name(good)), png(10, 10, 0)).expect("written");
        fs::write(dir.join(file_name(large)), png(10, 10, MAX_IMAGE_BYTES)).expect("written");
        fs::write(dir.join(file_name(text)), b"<script>not a picture</script>").expect("written");
        let w = Writing { signature: html_showing(&[good, large, text, missing, "Upper@Case"]), ..Writing::new(AccountId(1)) };
        let (pictures, unread) = load(&base, &w);
        assert_eq!(pictures.iter().map(|p| p.content_id.as_str()).collect::<Vec<_>>(), [good]);
        assert_eq!(unread, 3, "too large, not a picture, missing (an id that can't be a file is never looked for)");

        // At most MAX_IMAGES pictures for one signature.
        let ids: Vec<String> = (0..=MAX_IMAGES).map(|n| format!("img{n:016x}.{n}@mailalm")).collect();
        for id in &ids {
            fs::write(dir.join(file_name(id)), png(2, 2, 0)).expect("written");
        }
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let w = Writing { signature: html_showing(&refs), ..Writing::new(AccountId(1)) };
        let (pictures, unread) = load(&base, &w);
        assert_eq!((pictures.len(), unread), (MAX_IMAGES, 1));
        assert_eq!(shown_in(&w.signature, &pictures).len(), MAX_IMAGES);
        let _ = fs::remove_dir_all(&base);
    }

    /// A picture of the account kept under the same content id as a picture being saved, but
    /// another one, keeps its id: the one saved gets a new one. The same picture keeps it.
    #[test]
    fn a_picture_saved_never_takes_another_ones_content_id() {
        let id = "img00000000000000aa.1@mailalm";
        let logo = InlineImage::with_content_id(png(20, 10, 0), id).expect("a picture");
        let other = InlineImage::with_content_id(png(30, 10, 0), id).expect("a picture");
        let mut w = Writing { signature: html_of(&logo), pictures: vec![logo.clone()], ..Writing::new(AccountId(1)) };
        w.templates.push(Template { name: "A".into(), subject: String::new(), html: String::new() });
        let (doc, pool) = w.with_pictures_of(&doc_with("x", &[(&other, None)]));
        let new_id = shown(&doc)[0].0.clone();
        assert_ne!(new_id, id);
        assert!(file_safe(&new_id));
        assert_eq!(pool.len(), 2);
        assert_eq!(doc.image(&new_id).map(|i| i.width), Some(30));
        let (doc, pool) = w.with_pictures_of(&doc_with("x", &[(&logo, Some(16))]));
        assert_eq!(shown(&doc), [(id.to_owned(), Some(16))]);
        assert_eq!(pool, [logo]);
    }

    fn html_of(image: &InlineImage) -> String {
        to_html(&doc_with("", &[(image, None)]))
    }

    /// The files no longer shown go once the settings are saved (a picture taken out, a template
    /// deleted, a write cut short), and the folder with the last; another file stays; an account
    /// removed takes its folder.
    #[test]
    fn pictures_no_longer_shown_are_deleted() {
        let base = temp("prune");
        let a = InlineImage::with_content_id(png(10, 10, 0), "img00000000000000a1.1@mailalm").expect("a picture");
        let b = InlineImage::with_content_id(png(10, 10, 1), "img00000000000000b2.2@mailalm").expect("a picture");
        let mut w = Writing::new(AccountId(2));
        save(&base, &mut w, &doc_with("Alex", &[(&a, None), (&b, None)]), None);
        save(&base, &mut w, &doc_with("Template", &[(&b, None)]), Some(0));
        let dir = folder(&base, AccountId(2));
        let file_a = dir.join(file_name(&a.content_id));
        let file_b = dir.join(file_name(&b.content_id));
        assert!(file_a.is_file() && file_b.is_file());

        // The signature without its first picture: kept until the settings are saved.
        save(&base, &mut w, &doc_with("Alex", &[(&b, None)]), None);
        assert_eq!(w.pictures, [b.clone()]);
        assert!(file_a.is_file(), "the settings on the disk may still name it");
        let stray = dir.join(format!("{}.123-4.tmp", file_name(&a.content_id)));
        fs::write(&stray, b"cut short").expect("written");
        prune(&base, &w).expect("pruned");
        assert!(!file_a.exists() && !stray.exists() && file_b.is_file());

        // The signature emptied, then the template deleted: the last picture goes, and its folder.
        save(&base, &mut w, &Document::new(), None);
        prune(&base, &w).expect("pruned");
        assert!(file_b.is_file(), "the template still shows it");
        w.templates.clear();
        w.drop_unused_pictures();
        assert!(w.pictures.is_empty());
        prune(&base, &w).expect("pruned");
        assert!(!dir.exists());

        // Another program's file is left; the account removed takes the folder all the same.
        save(&base, &mut w, &doc_with("Alex", &[(&a, None)]), None);
        fs::write(dir.join("desktop.ini"), b"").expect("written");
        w.signature.clear();
        w.drop_unused_pictures();
        prune(&base, &w).expect("pruned");
        assert!(dir.join("desktop.ini").is_file() && !file_a.exists());
        remove_account(&base, AccountId(2)).expect("removed");
        assert!(!dir.exists());
        remove_account(&base, AccountId(2)).expect("nothing to remove");
        let _ = fs::remove_dir_all(&base);
    }
}
