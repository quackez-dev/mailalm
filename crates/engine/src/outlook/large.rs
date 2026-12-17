//! A message too large for one request to Graph ([`ONE_REQUEST`]), sent or kept as a draft: a
//! light version of it (no attachment) is made in Drafts, its files are added one by one, and a
//! message to send is then sent from there (Graph moves it to Sent Items). A draft left
//! unfinished by an error is deleted: a message never goes without one of its files.

use mailalm_mime::Outgoing;
use mailalm_net::NetError;
use mailalm_net::graph::{ONE_REQUEST, Part};

use super::{Outlook, describe};
use crate::mail_worker::MailWorker;

/// The largest written message put together: what MailALM reads back of one (25 MB of
/// attachments are 35 MB once written).
const MAX_WRITTEN: usize = 40 << 20;

/// A draft's light source, and whether the pictures its HTML shows are to be added after.
fn light_source(message: &Outgoing, draft: bool) -> Result<(Vec<u8>, bool), String> {
    let write = |pictures: bool| {
        let light = message.without_files(pictures);
        if draft { mailalm_mime::build_draft(&light) } else { mailalm_mime::build_for_api(&light) }
    };
    let (raw, _) = write(true)?;
    if raw.len() <= ONE_REQUEST {
        return Ok((raw, false));
    }
    let (raw, _) = write(false)?;
    if raw.len() <= ONE_REQUEST {
        return Ok((raw, true));
    }
    Err(format!("its text alone weighs {:.1} MB, and Microsoft takes at most {:.0} MB", raw.len() as f64 / 1e6, ONE_REQUEST as f64 / 1e6))
}

/// The file name a picture of the HTML is added under.
fn picture_name(n: usize, content_type: &str) -> String {
    let kind: String = content_type.rsplit('/').next().unwrap_or_default().chars().take_while(char::is_ascii_alphanumeric).take(8).collect();
    format!("image{}.{}", n.saturating_add(1), if kind.is_empty() { "png" } else { kind.as_str() })
}

impl Outlook {
    /// Sends a message of `size` bytes once written, through Drafts. The error is as the user
    /// reads it.
    pub(super) fn send_in_parts(&mut self, message: &Outgoing, size: usize) -> Result<(), String> {
        let id = self.draft_in_parts(message, size, false)?;
        self.call(|c| c.send_draft(&id)).map_err(|e| {
            let text = describe(&e);
            // It may have gone: that draft is then the copy in Sent Items, not to be deleted.
            if matches!(e, NetError::Unconfirmed(_)) { text } else { self.without_leftover(&id, text) }
        })
    }

    /// Puts a message of `size` bytes once written together in Drafts, all of its files in it:
    /// its immutable id.
    pub(super) fn draft_in_parts(&mut self, message: &Outgoing, size: usize, draft: bool) -> Result<String, String> {
        if size > MAX_WRITTEN {
            return Err(format!("it weighs {} MB once written, and MailALM takes at most {} MB. Remove or shrink an attachment, or share the file by a link", size.div_ceil(1 << 20), MAX_WRITTEN >> 20));
        }
        // MailALM adds no file to a meeting message, so none is this large; what Graph makes of one
        // in Drafts is not known.
        if message.calendar.is_some() {
            return Err("a meeting message this large can't be sent from an Outlook account".to_owned());
        }
        let (light, pictures) = light_source(message, draft)?;
        let id = self.call(|c| c.create_draft(&light)).map_err(|e| describe(&e))?;
        match self.fill(&id, message, pictures) {
            Ok(()) => Ok(id),
            Err(e) => Err(self.without_leftover(&id, describe(&e))),
        }
    }

    /// Adds to the draft what its light source left out.
    fn fill(&mut self, id: &str, message: &Outgoing, pictures: bool) -> Result<(), NetError> {
        if !message.bcc.is_empty() {
            self.call(|c| c.set_bcc(id, &message.bcc))?;
        }
        if pictures && let Some(html) = &message.html {
            for (n, image) in html.images.iter().enumerate() {
                if !image.is_valid() {
                    return Err(NetError::Invalid("a picture in the message could not be written".to_owned()));
                }
                let content_type = image.content_type.to_ascii_lowercase();
                let name = picture_name(n, &content_type);
                let part = Part { name: &name, content_type: &content_type, content_id: Some(image.content_id.as_str()), bytes: &image.bytes };
                self.call(|c| c.attach(id, &part))?;
            }
        }
        for a in &message.attachments {
            let (content_type, name) = mailalm_mime::attachment_type_and_name(a);
            let part = Part { name: &name, content_type: &content_type, content_id: None, bytes: &a.bytes };
            self.call(|c| c.attach(id, &part))?;
        }
        Ok(())
    }

    /// Deletes the draft an error left unfinished: the error, which says so when it could not be.
    fn without_leftover(&mut self, id: &str, error: String) -> String {
        match self.drop_draft(id) {
            Ok(()) => error,
            Err(e) => {
                log::warn!("the unfinished copy of a message could not be deleted from Drafts: {e}");
                format!("{error}. An unfinished copy may be left in Drafts: delete it there")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mailalm_mime::{HtmlBody, InlineImage, OutgoingAttachment};
    use mailalm_model::Person;

    use super::*;

    fn message(text: usize, picture: usize) -> Outgoing {
        Outgoing {
            from: Person { name: String::new(), address: "zoe@outlook.example".into() },
            to: vec![Person { name: String::new(), address: "alex@example.com".into() }],
            text: "a line of text\n".repeat(text / 15),
            html: Some(HtmlBody {
                html: "<p><img src=\"cid:p1@mailalm\"></p>".into(),
                images: vec![InlineImage { content_id: "p1@mailalm".into(), content_type: "image/png".into(), bytes: vec![1; picture], ..InlineImage::default() }],
            }),
            attachments: vec![OutgoingAttachment::new("slides.pptx", vec![2; 4_000_000])],
            ..Outgoing::default()
        }
    }

    /// The light source leaves the attachments out, the pictures too when they are too large, and
    /// is refused when the text alone is.
    #[test]
    fn a_light_source_fits_one_request() {
        let (raw, pictures) = light_source(&message(100, 1000), false).expect("light");
        assert!(!pictures && raw.len() <= ONE_REQUEST && String::from_utf8_lossy(&raw).contains("image/png"));
        let (raw, pictures) = light_source(&message(100, 3_000_000), true).expect("lighter");
        assert!(pictures && raw.len() <= ONE_REQUEST && !String::from_utf8_lossy(&raw).contains("image/png"));
        assert!(light_source(&message(4_000_000, 10), false).is_err_and(|e| e.contains("text alone")));
    }

    #[test]
    fn pictures_are_named_by_their_type() {
        assert_eq!(picture_name(0, "image/jpeg"), "image1.jpeg");
        assert_eq!(picture_name(1, "image/svg+xml"), "image2.svg");
        assert_eq!(picture_name(2, "image/"), "image3.png");
    }
}
