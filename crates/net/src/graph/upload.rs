//! A message too large for one request to Graph, put together in Drafts (MailALM's own): the
//! draft is made from a light MIME source ([`GraphClient::create_draft`]), each file is added to
//! it ([`GraphClient::attach`]), then it is sent ([`GraphClient::send_draft`]).
//!
//! A file under 3 MB goes whole, in a request to Graph. A larger one needs an upload session:
//! Graph gives an address, outside of itself, where its bytes are sent piece after piece
//! (<https://learn.microsoft.com/en-us/graph/outlook-large-attachments>). That address is taken
//! only at one of [`UPLOAD_URLS`] (the user's choices, docs/domaines.md), over https on port 443;
//! it carries its own short-lived permission, so the access token never goes there, and the
//! address itself never goes into an error nor a log.

use std::time::Duration;

use mailalm_model::Person;
use serde_json::{Value, json};

use super::{BUSY_ROUNDS, GraphClient, MAX_JSON, MAX_LINK, PREFER, backoff_secs, check, convert, json_of, seg};
use crate::http::{Agent, Request, Url};
use crate::{NetError, Result, clip};

/// The only places Graph may say to upload a file to: the one its documentation shows, and the
/// one it gives for a personal account (seen on 2026-12-16 with a hotmail.com address).
pub const UPLOAD_URLS: [&str; 2] = ["https://outlook.office.com", "https://outlook.office365.com"];
/// The most one request to Graph carries: a message's source, or a file, of 3 MB, which Graph
/// receives as 4 MB of base64. Anything larger goes in parts.
pub const ONE_REQUEST: usize = 3 * 1000 * 1000;
/// The bytes sent in one piece (Microsoft asks for less than 4 MB).
const PIECE: usize = 3 << 20;
/// The largest answer to a piece read.
const MAX_ANSWER: usize = 1 << 20;
/// What Graph says of a file it counts as small enough to go whole.
const TOO_SMALL: &str = "ErrorAttachmentSizeShouldNotBeLessThanMinimumSize";

/// A file added to a draft, or a picture its HTML shows.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    pub name: &'a str,
    pub content_type: &'a str,
    /// The picture's content id, without angle brackets (the HTML names it `cid:<id>`); `None`
    /// for a file.
    pub content_id: Option<&'a str>,
    pub bytes: &'a [u8],
}

impl std::fmt::Debug for Part<'_> {
    /// Without the name nor the content.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Part").field("content_type", &self.content_type).field("bytes", &self.bytes.len()).finish()
    }
}

impl GraphClient {
    /// Adds a file (or a picture of the HTML) to the draft `message`: whole under
    /// [`ONE_REQUEST`], else through an upload session. After an error the draft may have the
    /// file or not: it is to be deleted, never sent.
    pub fn attach(&mut self, message: &str, part: &Part<'_>) -> Result<()> {
        if !convert::id_ok(message) {
            return Err(NetError::Invalid("not a message id".into()));
        }
        if part.bytes.len() >= ONE_REQUEST
            && let Some(address) = self.upload_session(message, part)?
        {
            // Graph's own connection would sit idle meanwhile, maybe minutes: Graph may close it,
            // and what comes next (a POST, never made twice) would fail on it.
            self.agent.close();
            return upload(&address, part.bytes);
        }
        self.attach_whole(message, part)
    }

    /// `POST /me/messages/{id}/attachments`. Not sent again once it went out (the file would be
    /// there twice), but for an answer that says nothing was done.
    fn attach_whole(&mut self, message: &str, part: &Part<'_>) -> Result<()> {
        let mut file = json!({
            "@odata.type": "#microsoft.graph.fileAttachment",
            "name": part.name,
            "contentType": part.content_type,
            "contentBytes": crate::base64::encode(part.bytes),
        });
        if let Some(id) = part.content_id {
            file["isInline"] = json!(true);
            file["contentId"] = json!(id);
        }
        let body = serde_json::to_vec(&file).map_err(|e| NetError::Invalid(e.to_string()))?;
        let req = Request::post(&format!("{}/me/messages/{}/attachments", self.base, seg(message)), "application/json", body, MAX_JSON);
        let resp = self.exchange(req, "application/json", PREFER, &[429, 503], false).map_err(|f| self.hide(f.error))?;
        check(&resp).map_err(|e| self.hide(e))
    }

    /// Asks Graph where to upload the file (`createUploadSession`): an address checked to be at
    /// one of [`UPLOAD_URLS`]. `None`: Graph counts the file as small enough to go whole.
    fn upload_session(&mut self, message: &str, part: &Part<'_>) -> Result<Option<String>> {
        let mut item = json!({
            "attachmentType": "file",
            "name": part.name,
            "contentType": part.content_type,
            "size": part.bytes.len(),
        });
        if let Some(id) = part.content_id {
            item["isInline"] = json!(true);
            item["contentId"] = json!(id);
        }
        let body = serde_json::to_vec(&json!({ "AttachmentItem": item })).map_err(|e| NetError::Invalid(e.to_string()))?;
        let url = format!("{}/me/messages/{}/attachments/createUploadSession", self.base, seg(message));
        let resp = self.call(Request::post(&url, "application/json", body, MAX_JSON), "application/json", PREFER)?;
        if resp.status == 400 {
            let body: Option<Value> = serde_json::from_slice(&resp.body).ok();
            if convert::error_codes(body.as_ref()).iter().any(|c| c.eq_ignore_ascii_case(TOO_SMALL)) {
                return Ok(None);
            }
        }
        check(&resp).map_err(|e| self.hide(e))?;
        let v = json_of(&resp)?;
        let address = v
            .get("uploadUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| NetError::Protocol("Microsoft Graph didn't say where to upload the attachment".into()))?;
        upload_address_ok(address, &self.uploads)?;
        Ok(Some(address.to_owned()))
    }

    /// Sets a draft's Bcc recipients (`PATCH /me/messages/{id}`), whatever Graph kept of the
    /// source's Bcc header.
    pub fn set_bcc(&mut self, message: &str, bcc: &[Person]) -> Result<()> {
        if !convert::id_ok(message) {
            return Err(NetError::Invalid("not a message id".into()));
        }
        let people: Vec<Value> = bcc
            .iter()
            .map(|p| {
                let mut address = json!({"address": p.address});
                if !p.name.trim().is_empty() {
                    address["name"] = json!(p.name);
                }
                json!({ "emailAddress": address })
            })
            .collect();
        let body = serde_json::to_vec(&json!({ "bccRecipients": people })).map_err(|e| NetError::Invalid(e.to_string()))?;
        let req = Request { body, ..Request::new("PATCH", &format!("{}/me/messages/{}", self.base, seg(message)), MAX_JSON) }.header("Content-Type", "application/json");
        let resp = self.call(req, "application/json", PREFER)?;
        check(&resp).map_err(|e| self.hide(e))
    }

    /// Sends a draft (`POST /me/messages/{id}/send`), which Graph then moves to Sent Items. Never
    /// sent again once it went out, as [`GraphClient::send_mime`].
    pub fn send_draft(&mut self, message: &str) -> Result<()> {
        if !convert::id_ok(message) {
            return Err(NetError::Invalid("not a message id".into()));
        }
        self.send_once(Request::new("POST", &format!("{}/me/messages/{}/send", self.base, seg(message)), MAX_JSON))
    }
}

/// Whether `address` is at one of `places` (`https://outlook.office.com`: that very host, its
/// scheme and its port). The error names the host alone: the rest of the address is a permission.
fn upload_address_ok<P: AsRef<str>>(address: &str, places: &[P]) -> Result<()> {
    let unusable = || NetError::Protocol("Microsoft Graph gave an upload address that can't be used".into());
    if address.len() > MAX_LINK || address.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(unusable());
    }
    let at = Url::parse(address).map_err(|_| unusable())?;
    let mut hosts = Vec::with_capacity(places.len());
    for place in places {
        let place = Url::parse(place.as_ref())?;
        if (at.https, &at.host, at.port) == (place.https, &place.host, place.port) {
            return Ok(());
        }
        hosts.push(place.host);
    }
    Err(NetError::Protocol(format!(
        "Microsoft asked to upload the attachment to {}, where MailALM doesn't send files (only {})",
        clip(&at.host),
        hosts.join(", ")
    )))
}

/// Sends a file's bytes to its upload address, in order, a piece at a time, on a connection of
/// its own. The address alone says who sends: no token. Any answer but the expected one ends it.
fn upload(address: &str, bytes: &[u8]) -> Result<()> {
    let secrets = secrets_of(address);
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let mut agent = Agent::default();
    let total = bytes.len();
    let mut start = 0usize;
    for piece in bytes.chunks(PIECE) {
        let end = start.saturating_add(piece.len());
        let req = Request { body: piece.to_vec(), ..Request::new("PUT", address, MAX_ANSWER) }
            .header("Content-Type", "application/octet-stream")
            .header("Content-Range", &format!("bytes {start}-{}/{total}", end.saturating_sub(1)))
            .header("Accept", "application/json");
        let mut round = 0;
        let resp = loop {
            round += 1;
            let resp = agent.send(&req, true).map_err(|f| f.error.without(&secrets))?;
            if !matches!(resp.status, 429 | 503) || round >= BUSY_ROUNDS {
                break resp;
            }
            std::thread::sleep(Duration::from_secs(backoff_secs(resp.header("Retry-After"), round)));
        };
        let body: Option<Value> = serde_json::from_slice(&resp.body).ok();
        if !resp.ok() {
            // Never NetError::Auth: the account's sign-in has nothing to do with it. The code
            // alone, not the message, which could repeat a part of the address.
            let code = convert::error_codes(body.as_ref()).into_iter().next().unwrap_or_default();
            let what = format!("the upload of an attachment failed (HTTP {} {})", resp.status, clip(&code)).replace(" )", ")");
            return Err(NetError::Server(what).without(&secrets));
        }
        // 201: the whole file is there. Else the answer says where the next piece starts.
        let missing = if resp.status == 201 { None } else { next_expected(body.as_ref()) };
        let wrong = if end == total { missing.is_some() } else { resp.status == 201 || missing.is_some_and(|n| n != end) };
        if wrong {
            return Err(NetError::Protocol("Microsoft didn't take the whole attachment".into()));
        }
        start = end;
    }
    Ok(())
}

/// Where the next piece starts, as an answer to a piece says it (`nextExpectedRanges`: `"2097152"`
/// or `"2097152-3483321"`; its first letter may be a capital).
fn next_expected(body: Option<&Value>) -> Option<usize> {
    let ranges = body?.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case("nextExpectedRanges"))?.1;
    ranges.as_array()?.first()?.as_str()?.split('-').next()?.trim().parse().ok()
}

/// What an error must not repeat of an upload address: itself, its query and its long values.
fn secrets_of(address: &str) -> Vec<String> {
    let mut out = vec![address.to_owned()];
    if let Some((_, query)) = address.split_once('?') {
        out.push(query.to_owned());
        out.extend(query.split('&').filter_map(|p| p.split_once('=')).map(|(_, v)| v.to_owned()).filter(|v| v.len() >= 16));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files go to [`UPLOAD_URLS`] alone, whatever Graph answers; the error never shows the
    /// address.
    #[test]
    fn only_outlooks_own_upload_address_is_taken() {
        assert!(upload_address_ok("https://outlook.office.com/api/v2.0/Users('a@b')/AttachmentSessions('x')?authtoken=eyJ", &UPLOAD_URLS).is_ok());
        assert!(upload_address_ok("https://outlook.office365.com/api/v2.0/Users('a@b')/AttachmentSessions('x')?authtoken=eyJ", &UPLOAD_URLS).is_ok());
        assert!(upload_address_ok("HTTPS://Outlook.Office.com:443/x?authtoken=eyJ", &UPLOAD_URLS).is_ok());
        let long = format!("https://outlook.office.com/{}", "a".repeat(MAX_LINK));
        for bad in [
            "http://outlook.office.com/x?authtoken=eyJsecret",
            "https://outlook.office.com:8443/x?authtoken=eyJsecret",
            "http://outlook.office365.com/x?authtoken=eyJsecret",
            "https://outlook.office.com.evil.example/x?authtoken=eyJsecret",
            "https://outlook.office365.com.evil.example/x?authtoken=eyJsecret",
            "https://office365.com/x?authtoken=eyJsecret",
            "https://evil.example/outlook.office.com?authtoken=eyJsecret",
            "https://outlook.office.com@evil.example/x?authtoken=eyJsecret",
            "https://sub.outlook.office.com/x?authtoken=eyJsecret",
            "https://outlook.office.com/x y?authtoken=eyJsecret",
            "https://outlook.office.com/x\r\nHost: evil?authtoken=eyJsecret",
            "//outlook.office.com/x?authtoken=eyJsecret",
            "eyJsecret",
            "",
            long.as_str(),
        ] {
            match upload_address_ok(bad, &UPLOAD_URLS) {
                Err(NetError::Protocol(m)) => assert!(!m.contains("eyJ") && m.len() < 400, "{m}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

    #[test]
    fn the_next_piece_is_where_the_answer_says() {
        assert_eq!(next_expected(Some(&json!({"nextExpectedRanges": ["2097152"]}))), Some(2_097_152));
        assert_eq!(next_expected(Some(&json!({"NextExpectedRanges": ["2097152-3483321"]}))), Some(2_097_152));
        for nothing in [json!({"nextExpectedRanges": []}), json!({"nextExpectedRanges": ["x"]}), json!({}), json!([1])] {
            assert_eq!(next_expected(Some(&nothing)), None);
        }
        assert_eq!(next_expected(None), None);
    }
}
