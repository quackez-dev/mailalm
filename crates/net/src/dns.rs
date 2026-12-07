//! DNS TXT lookups through the system's resolver, for the sender pictures: a sender's domain's
//! BIMI record (`default._bimi.<domain>`) and DMARC record (`_dmarc.<domain>`).
//!
//! On Windows, `DnsQuery_W` (dnsapi.dll) asks the resolver Windows is set to use, as any program
//! does to find a server's address: no other server is chosen here, no hosts file, NetBIOS or
//! multicast name is looked at. Elsewhere, nothing is asked and no record is found (MailALM ships
//! for Windows only; the code stays portable).
//!
//! What comes back is hostile: the records read, the strings of one record and its length are
//! capped, and every string is read up to its end or a cap, whichever comes first.
//!
//! The only `unsafe` code of MailALM's own is here, in the Windows module below (the workspace
//! forbids it everywhere else; this crate denies it, and allows it in that module alone): calling
//! `DnsQuery_W`, walking the list it gives, then giving that list back with `DnsFree`.

use crate::{NetError, Result};

/// The longest name asked about.
const MAX_NAME: usize = 253;
/// The longest label of a name.
const MAX_LABEL: usize = 63;
/// The most TXT records kept from one answer.
#[cfg(windows)]
const MAX_RECORDS: usize = 32;
/// The most strings read from one record.
const MAX_STRINGS: usize = 64;
/// The longest record kept (its strings joined), in characters: a longer one is left out.
const MAX_RECORD: usize = 4096;
/// The most records of an answer walked (TXT or not).
#[cfg(windows)]
const MAX_WALK: usize = 256;
/// The longest string read through one pointer, in UTF-16 units (a DNS string has 255 bytes at
/// most).
#[cfg(windows)]
const MAX_STRING_UNITS: usize = 1024;

/// Whether `name` is a name MailALM asks the DNS about: at least two labels of 1 to 63 ASCII
/// letters, digits, hyphens or underscores (`_bimi`, `_dmarc`), none starting or ending with a
/// hyphen, at most 253 characters in all; a last label that isn't all digits (no IP address).
pub fn name_ok(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NAME {
        return false;
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &str| {
        (1..=MAX_LABEL).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    labels.iter().all(|l| label_ok(l)) && labels.last().is_some_and(|l| !l.bytes().all(|b| b.is_ascii_digit()))
}

/// The TXT records of `name`, each one's strings joined into one text (as SPF and DMARC read
/// them), at most 32. No such name, or no TXT record: an empty list. Any other failure (no
/// network, the resolver failed, a refusal) is an error. Elsewhere than on Windows: always an
/// empty list.
pub fn txt_records(name: &str) -> Result<Vec<String>> {
    if !name_ok(name) {
        return Err(NetError::Invalid("not a DNS name MailALM looks up".into()));
    }
    system::txt(name)
}

/// A record's strings joined, or `None` when it is longer than [`MAX_RECORD`] characters.
#[cfg_attr(not(windows), allow(dead_code))]
fn joined(strings: impl Iterator<Item = String>) -> Option<String> {
    let mut text = String::new();
    for s in strings.take(MAX_STRINGS) {
        text.push_str(&s);
        if text.chars().count() > MAX_RECORD {
            return None;
        }
    }
    Some(text)
}

#[cfg(not(windows))]
mod system {
    use crate::Result;

    /// Nothing is asked: MailALM looks up DNS records on Windows only.
    pub(super) fn txt(_name: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::NetworkManagement::Dns::{
        DNS_QUERY_NO_HOSTS_FILE, DNS_QUERY_NO_LOCAL_NAME, DNS_QUERY_NO_MULTICAST, DNS_QUERY_NO_NETBT, DNS_RECORDA, DNS_RECORDW, DNS_TYPE_TEXT, DnsFree,
        DnsFreeRecordList, DnsQuery_W,
    };

    use super::{MAX_RECORDS, MAX_STRING_UNITS, MAX_STRINGS, MAX_WALK, joined};
    use crate::{NetError, Result};

    /// `ERROR_SUCCESS`.
    const SUCCESS: u32 = 0;
    /// `DNS_ERROR_RCODE_NAME_ERROR`: no such name (NXDOMAIN).
    const NAME_ERROR: u32 = 9003;
    /// `DNS_INFO_NO_RECORDS`: the name has no record of that type.
    const NO_RECORDS: u32 = 9501;
    /// `DnsSectionAnswer`: a record of the answer itself (the low two bits of its flags).
    const ANSWER: u32 = 1;

    /// The TXT records of `name` (already checked by [`super::name_ok`]), through `DnsQuery_W`.
    pub(super) fn txt(name: &str) -> Result<Vec<String>> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let options = DNS_QUERY_NO_HOSTS_FILE | DNS_QUERY_NO_NETBT | DNS_QUERY_NO_MULTICAST | DNS_QUERY_NO_LOCAL_NAME;
        let mut first: *mut DNS_RECORDA = ptr::null_mut();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call; `first` is a
        // valid place for the list's pointer; the extra and reserved arguments are null, as
        // the documentation asks. The list given (if any) is read below, then freed once, by
        // `DnsFree` with `DnsFreeRecordList`, as the documentation says, and never used after.
        // DnsQuery_W fills a `DNS_RECORDW` list: its declaration says `DNS_RECORDA` (Microsoft's
        // metadata has one type for both), and the two have the same layout but for the
        // strings, which are UTF-16 in the W form.
        let status = unsafe { DnsQuery_W(wide.as_ptr(), DNS_TYPE_TEXT, options, ptr::null_mut(), &mut first, ptr::null_mut()) };
        let records = if first.is_null() { Vec::new() } else { read_list(first.cast::<DNS_RECORDW>().cast_const()) };
        if !first.is_null() {
            // SAFETY: `first` is the list DnsQuery_W gave, not freed yet, and not read after.
            unsafe { DnsFree(first.cast::<c_void>().cast_const(), DnsFreeRecordList) };
        }
        match status {
            SUCCESS => Ok(records),
            NAME_ERROR | NO_RECORDS => Ok(Vec::new()),
            code => Err(NetError::Io(format!("the DNS lookup failed (error {code})"))),
        }
    }

    /// The TXT records of the answer section of the list starting at `first`, each one's strings
    /// joined; capped.
    fn read_list(first: *const DNS_RECORDW) -> Vec<String> {
        let mut out = Vec::new();
        let mut rec = first;
        let mut walked = 0usize;
        // SAFETY: `rec` is null or a record of the list DnsQuery_W gave, which stays allocated
        // until the caller frees it after this returns. Every field is read through the raw
        // pointer (its provenance covers the whole allocation, `pStringArray` included, which
        // holds `dwStringCount` pointers though declared with one). A TXT record's strings are
        // NUL-terminated UTF-16, each read up to its NUL or `MAX_STRING_UNITS`.
        unsafe {
            while !rec.is_null() && walked < MAX_WALK && out.len() < MAX_RECORDS {
                walked += 1;
                let section = (*rec).Flags.DW & 0b11;
                if (*rec).wType == DNS_TYPE_TEXT && section == ANSWER {
                    let count = usize::try_from((*rec).Data.TXT.dwStringCount).unwrap_or(0).min(MAX_STRINGS);
                    let array = ptr::addr_of!((*rec).Data.TXT.pStringArray).cast::<*mut u16>();
                    let mut strings = Vec::with_capacity(count);
                    for i in 0..count {
                        let p: *const u16 = (*array.add(i)).cast_const();
                        if p.is_null() {
                            continue;
                        }
                        let mut n = 0usize;
                        while n < MAX_STRING_UNITS && *p.add(n) != 0 {
                            n += 1;
                        }
                        strings.push(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                    }
                    if let Some(text) = joined(strings.into_iter()) {
                        out.push(text);
                    }
                }
                rec = (*rec).pNext.cast_const();
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dns_names_are_looked_up() {
        assert!(name_ok("default._bimi.example.com"));
        assert!(name_ok("_dmarc.mail.example.co.uk"));
        assert!(name_ok("xn--bcher-kva.example"));
        assert!(!name_ok("example"), "one label");
        assert!(!name_ok(""));
        assert!(!name_ok("a..example"), "an empty label");
        assert!(!name_ok("-a.example") && !name_ok("a-.example"));
        assert!(!name_ok("a b.example") && !name_ok("a\0.example") && !name_ok("a/b.example"));
        assert!(!name_ok("10.0.0.1"), "an IP address");
        assert!(!name_ok(&format!("{}.example", "a".repeat(64))), "a label too long");
        assert!(!name_ok(&format!("{}example", "a.".repeat(130))), "a name too long");
        assert!(!name_ok("bücher.example"), "not punycode");
        assert!(matches!(txt_records("not a name"), Err(NetError::Invalid(_))));
    }

    #[test]
    fn a_record_is_its_strings_joined_capped() {
        assert_eq!(joined(["v=BIMI1; ", "l=https://x.example/l.svg"].into_iter().map(String::from)).as_deref(), Some("v=BIMI1; l=https://x.example/l.svg"));
        assert_eq!(joined(std::iter::empty()).as_deref(), Some(""));
        assert_eq!(joined(std::iter::repeat_n("a".repeat(255), 17)), None, "more than 4096 characters");
    }
}
