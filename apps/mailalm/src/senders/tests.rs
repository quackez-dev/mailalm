use std::collections::HashMap;

use super::bimi::{self, Bimi, Dmarc as Policy};
use super::cache::{self, Entry, Kind, Passes};
use super::*;

// ---- BIMI and DMARC records ----

#[test]
fn a_bimi_record_gives_its_logo_address() {
    let logo = |u: &str| Some(Bimi::Logo(u.to_owned()));
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=https://example.com/logo.svg; a=https://example.com/vmc.pem"), logo("https://example.com/logo.svg"));
    // Spaces and case.
    assert_eq!(bimi::parse_bimi("  V = bimi1 ;L= https://example.com/a.svg ;"), logo("https://example.com/a.svg"));
    assert_eq!(bimi::parse_bimi("v=BIMI1;l=HTTPS://Example.com/a.svg"), logo("HTTPS://Example.com/a.svg"));
    // Several addresses (older drafts): the first.
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=https://a.example/1.svg,https://b.example/2.svg"), logo("https://a.example/1.svg"));
    // `l=` empty: the domain declines.
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=; a=;"), Some(Bimi::Declined));
}

#[test]
fn a_bimi_record_without_an_https_logo_gives_none() {
    assert_eq!(bimi::parse_bimi("v=BIMI1; a=https://example.com/vmc.pem"), None, "no l=");
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=http://example.com/logo.svg"), None, "plain http");
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=https://"), None, "no host");
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=https://example.com/a b.svg"), None, "a space");
    assert_eq!(bimi::parse_bimi("v=BIMI1; l=file:///c:/logo.svg"), None);
    assert_eq!(bimi::parse_bimi(&format!("v=BIMI1; l=https://example.com/{}", "a".repeat(2100))), None, "too long");
    assert_eq!(bimi::parse_bimi("l=https://example.com/logo.svg; v=BIMI1"), None, "v= not first");
    assert_eq!(bimi::parse_bimi("v=BIMI2; l=https://example.com/logo.svg"), None);
    assert_eq!(bimi::parse_bimi("v=spf1 include:example.com -all"), None);
}

#[test]
fn a_dmarc_policy_is_enforced_only_at_quarantine_or_reject_for_all_mail() {
    let d = bimi::parse_dmarc("v=DMARC1; p=reject; rua=mailto:d@example.com").expect("a record");
    assert_eq!(d, Policy { p: "reject".to_owned(), sp: None, pct: 100 });
    assert!(bimi::enforced(&d));
    assert!(bimi::enforced(&bimi::parse_dmarc("v=DMARC1; p=Quarantine; sp=reject").expect("a record")));
    let q = bimi::parse_dmarc("v=DMARC1; p=Quarantine; sp=none").expect("a record");
    assert!(!bimi::enforced(&q), "sp=none: the logo would stand for subdomains' mail too");
    assert!(!bimi::enforced(&bimi::parse_dmarc("v=DMARC1; p=none; sp=reject").expect("a record")));
    assert!(!bimi::enforced(&bimi::parse_dmarc("v=DMARC1; p=reject; pct=50").expect("a record")));
    assert_eq!(bimi::parse_dmarc("v=DMARC1; rua=mailto:d@example.com"), None, "no p=");
    assert_eq!(bimi::parse_dmarc("v=DMARC1; p=reject; pct=lots"), None);
}

#[test]
fn the_organizational_domain_comes_from_the_public_suffix_list() {
    let org = |d: &str| bimi::org_domain(d);
    assert_eq!(org("example.com").as_deref(), Some("example.com"));
    assert_eq!(org("mail.example.com").as_deref(), Some("example.com"));
    assert_eq!(org("a.b.c.example.com").as_deref(), Some("example.com"));
    assert_eq!(org("news.example.co.uk").as_deref(), Some("example.co.uk"));
    assert_eq!(org("courriel.example.qc.ca").as_deref(), Some("example.qc.ca"));
    // A shared host's customer is its own organization, not the host.
    assert_eq!(org("support.shop.github.io").as_deref(), Some("shop.github.io"));
    // A public suffix itself: none (no picture from the internet).
    for suffix in ["com", "co.uk", "qc.ca", "github.io"] {
        assert_eq!(org(suffix), None, "{suffix}");
    }
    assert_eq!(bimi::org_of("Zoe <zoe@R1234.News.Example.COM>").as_deref(), Some("example.com"));
    assert_eq!(bimi::org_of("zoe@github.io"), None);
}

#[test]
fn only_a_real_domain_is_taken_from_an_address() {
    assert_eq!(bimi::domain_of("Zoe@Mail.Example.COM"), Some("mail.example.com".to_owned()));
    assert_eq!(bimi::domain_of(" <zoe@example.com.> "), Some("example.com".to_owned()));
    assert_eq!(bimi::domain_of("zoe@localhost"), None, "one label");
    assert_eq!(bimi::domain_of("zoe@[10.0.0.1]"), None);
    assert_eq!(bimi::domain_of("zoe@exa mple.com"), None);
    assert_eq!(bimi::domain_of("no address"), None);
    assert_eq!(bimi::domain_of("zoe@192.168.0.1"), None, "an address, not a name");
}

/// A resolver answering from a table, and the names it was asked.
fn resolver(table: &[(&str, &[&str])]) -> (HashMap<String, Vec<String>>, Vec<String>) {
    (table.iter().map(|(n, r)| ((*n).to_owned(), r.iter().map(|s| (*s).to_owned()).collect())).collect(), Vec::new())
}

fn look(domain: &str, table: &[(&str, &[&str])]) -> (Result<Option<String>, String>, Vec<String>) {
    let (records, mut asked) = resolver(table);
    let mut txt = |name: &str| {
        asked.push(name.to_owned());
        if name.contains("broken") {
            return Err("network: timed out".to_owned());
        }
        Ok(records.get(name).cloned().unwrap_or_default())
    };
    let found = bimi::find_logo(domain, &mut txt);
    (found, asked)
}

#[test]
fn a_logo_is_found_only_under_an_enforced_dmarc_policy() {
    let (found, asked) = look(
        "example.com",
        &[("_dmarc.example.com", &["v=DMARC1; p=reject"]), ("default._bimi.example.com", &["v=BIMI1; l=https://example.com/l.svg"])],
    );
    assert_eq!(found, Ok(Some("https://example.com/l.svg".to_owned())));
    assert_eq!(asked, ["_dmarc.example.com", "default._bimi.example.com"]);
    // p=none: BIMI is never asked.
    let (found, asked) = look("example.com", &[("_dmarc.example.com", &["v=DMARC1; p=none"]), ("default._bimi.example.com", &["v=BIMI1; l=https://example.com/l.svg"])]);
    assert_eq!(found, Ok(None));
    assert_eq!(asked, ["_dmarc.example.com"]);
    // No DMARC record at all.
    assert_eq!(look("example.com", &[("default._bimi.example.com", &["v=BIMI1; l=https://example.com/l.svg"])]).0, Ok(None));
    // Two BIMI records: none.
    let two: &[&str] = &["v=BIMI1; l=https://example.com/1.svg", "v=BIMI1; l=https://example.com/2.svg"];
    assert_eq!(look("example.com", &[("_dmarc.example.com", &["v=DMARC1; p=quarantine"]), ("default._bimi.example.com", two)]).0, Ok(None));
}

/// Only the organizational domain is asked about: its policy must hold for its subdomains too.
#[test]
fn a_policy_must_be_enforced_for_the_subdomains_too() {
    let (found, asked) = look(
        "example.com",
        &[("_dmarc.example.com", &["v=DMARC1; p=reject; sp=none"]), ("default._bimi.example.com", &["v=BIMI1; l=https://example.com/l.svg"])],
    );
    assert_eq!(found, Ok(None));
    assert_eq!(asked, ["_dmarc.example.com"]);
    // A record that declines: none.
    let (found, _) = look("example.com", &[("_dmarc.example.com", &["v=DMARC1; p=reject"]), ("default._bimi.example.com", &["v=spf1 -all", "v=BIMI1; l="])]);
    assert_eq!(found, Ok(None));
}

#[test]
fn a_dns_failure_is_an_error_not_a_none() {
    assert!(look("broken.example", &[]).0.is_err());
}

// ---- the cache ----

/// An entry of `kind` found at `at`, after `tries` failures in a row.
fn entry(kind: Kind, at: i64, tries: u8) -> Entry {
    let pixels = if kind == Kind::Picture { vec![7; (SIDE * SIDE * 4) as usize] } else { Vec::new() };
    Entry { kind, at, tag: String::new(), pixels, tries }
}

#[test]
fn what_is_found_is_kept_a_week_a_failure_less_long() {
    let now = 1_800_000_000;
    let day = 86_400;
    let fresh = |kind, at, tries| cache::fresh(&entry(kind, at, tries), now);
    assert!(fresh(Kind::Picture, now - 6 * day, 0));
    assert!(!fresh(Kind::Picture, now - 7 * day, 0));
    assert!(fresh(Kind::None, now - 6 * day, 0));
    assert!(!fresh(Kind::None, now - 8 * day, 0));
    // A failure: 10 minutes after the first, an hour after the second, a day after more.
    assert!(fresh(Kind::Failed, now - 9 * 60, 1));
    assert!(!fresh(Kind::Failed, now - 10 * 60, 1));
    assert!(fresh(Kind::Failed, now - 59 * 60, 2));
    assert!(!fresh(Kind::Failed, now - 60 * 60, 2));
    assert!(fresh(Kind::Failed, now - 23 * 3_600, 3));
    assert!(!fresh(Kind::Failed, now - 25 * 3_600, 3));
    assert!(fresh(Kind::Failed, now - 23 * 3_600, u8::MAX), "never longer than a day");
    assert!(!fresh(Kind::Failed, now - 25 * 3_600, u8::MAX));
    assert!(!fresh(Kind::Picture, now + 2 * day, 0), "a date ahead: the clock was changed");
    assert!(fresh(Kind::Picture, now + 60, 0));
}

#[test]
fn a_failure_waits_longer_each_time_up_to_a_day() {
    assert_eq!(cache::retry_after(1), 600);
    assert_eq!(cache::retry_after(2), 3_600);
    assert_eq!(cache::retry_after(3), 86_400);
    assert_eq!(cache::retry_after(u8::MAX), cache::RETRY);
    let now = 1_800_000_000;
    let failed = |at| Entry { kind: Kind::Failed, at, tag: "t".to_owned(), pixels: Vec::new(), tries: 0 };
    // Failures in a row, each counted from the one before.
    let first = settled(Some(Entry { kind: Kind::None, tag: "t".to_owned(), ..entry(Kind::None, now - 8 * 86_400, 0) }), failed(now), now);
    assert_eq!((first.kind, first.tries), (Kind::Failed, 1));
    assert!(matches!(from_entry(first.clone()), Got::Nothing(at) if at == now + 600), "tried again in 10 minutes");
    let later = now + 600;
    let second = settled(Some(first), failed(later), later);
    assert_eq!(second.tries, 2);
    assert!(matches!(from_entry(second.clone()), Got::Nothing(at) if at == later + 3_600), "then in an hour");
    let third = settled(Some(second), failed(later + 3_600), later + 3_600);
    assert_eq!(third.tries, 3);
    assert!(matches!(from_entry(third.clone()), Got::Nothing(at) if at == later + 3_600 + 86_400), "then in a day");
    let fourth = settled(Some(third.clone()), failed(later), later);
    assert_eq!((fourth.tries, cache::lasts(fourth.kind, fourth.tries)), (4, 86_400), "a day at most");
    assert_eq!(settled(Some(Entry { tries: u8::MAX, ..third.clone() }), failed(later), later).tries, u8::MAX, "counted without overflowing");
    // A picture found, or that there is none: back to no failure.
    let found = settled(Some(third.clone()), Entry { tag: "t".to_owned(), ..entry(Kind::Picture, later, 0) }, later);
    assert_eq!((found.kind, found.tries), (Kind::Picture, 0));
    let none = settled(Some(third.clone()), Entry { tag: "t".to_owned(), ..entry(Kind::None, later, 9) }, later);
    assert_eq!((none.kind, none.tries), (Kind::None, 0));
    // Another tag (the contact changed): its failures start over.
    assert_eq!(settled(Some(Entry { tag: "u".to_owned(), ..third }), failed(later), later).tries, 1);
    // The failures in a row are kept on disk.
    let dir = scratch("tries");
    let path = cache::site_path(&dir, "example.com");
    cache::write(&path, &dir, &fourth).expect("written");
    assert_eq!(cache::read(&path).map(|e| e.tries), Some(4));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_entry_is_read_back_as_written() {
    let picture = Entry { kind: Kind::Picture, at: 1_800_000_000, tag: "ck-42".to_owned(), pixels: vec![7; (SIDE * SIDE * 4) as usize], tries: 2 };
    assert_eq!(cache::decode(&cache::encode(&picture)), Some(picture.clone()));
    let none = Entry { kind: Kind::None, at: 5, tag: String::new(), pixels: Vec::new(), tries: 0 };
    assert_eq!(cache::decode(&cache::encode(&none)), Some(none));
    let failed = Entry { kind: Kind::Failed, at: 5, tag: "3".to_owned(), pixels: Vec::new(), tries: 7 };
    assert_eq!(cache::decode(&cache::encode(&failed)), Some(failed));
    let bytes = cache::encode(&picture);
    assert_eq!(cache::decode(&bytes[..bytes.len() - 1]), None, "cut short");
    assert_eq!(cache::decode(b"MALMPIC2"), None);
    // An entry of the version before (its pictures drawn over white): looked up again.
    let mut old = bytes.clone();
    old[..8].copy_from_slice(b"MALMPIC1");
    assert_eq!(cache::decode(&old), None, "an older version");
    assert_eq!(cache::decode(b"something else entirely"), None);
    let mut other = bytes.clone();
    other[16] = 9;
    assert_eq!(cache::decode(&other), None, "an unknown kind");
}

/// An entry as the version before wrote it (`MALMPIC2`: no failures in a row).
fn entry_v2(kind: u8, at: i64, tag: &str, pixels: &[u8]) -> Vec<u8> {
    let mut out = b"MALMPIC2".to_vec();
    out.extend_from_slice(&at.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(tag.len() as u16).to_le_bytes());
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(pixels);
    out
}

/// The entries of the version before are still read: their pictures aren't fetched again.
#[test]
fn an_entry_of_the_version_before_is_still_read() {
    let pixels = vec![5; (SIDE * SIDE * 4) as usize];
    let picture = cache::decode(&entry_v2(1, 1_800_000_000, "ck-42", &pixels)).expect("a picture of the version before");
    assert_eq!(picture, Entry { kind: Kind::Picture, at: 1_800_000_000, tag: "ck-42".to_owned(), pixels, tries: 0 });
    let none = cache::decode(&entry_v2(2, 5, "", &[])).expect("a none");
    assert_eq!((none.kind, none.tries), (Kind::None, 0));
    // A failure: one failure, tried again in 10 minutes.
    let failed = cache::decode(&entry_v2(3, 1_800_000_000, "3", &[])).expect("a failure");
    assert_eq!((failed.kind, failed.tries, failed.tag.as_str()), (Kind::Failed, 1, "3"));
    assert!(cache::fresh(&failed, 1_800_000_000 + 599) && !cache::fresh(&failed, 1_800_000_000 + 600));
    // Damaged as before: not read.
    assert_eq!(cache::decode(&entry_v2(1, 5, "", &[1, 2, 3])), None, "a picture cut short");
    assert_eq!(cache::decode(&entry_v2(9, 5, "", &[])), None, "an unknown kind");
    // Read from a file too.
    let dir = scratch("v2");
    let path = cache::gravatar_path(&dir, "zoe@example.com");
    std::fs::create_dir_all(path.parent().expect("its folder")).expect("a folder");
    std::fs::write(&path, entry_v2(1, 1_800_000_000, "", &picture.pixels)).expect("written");
    assert_eq!(cache::read(&path).map(|e| e.kind), Some(Kind::Picture));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_refresh_keeps_the_picture_found_before_until_tried_again() {
    let now = 1_800_000_000;
    let old = Entry { kind: Kind::Picture, at: now - 8 * 86_400, tag: "t".to_owned(), pixels: vec![1; (SIDE * SIDE * 4) as usize], tries: 0 };
    let failed = Entry { kind: Kind::Failed, at: now, tag: "t".to_owned(), pixels: Vec::new(), tries: 0 };
    let kept = settled(Some(old.clone()), failed.clone(), now);
    assert_eq!((kept.kind, &kept.pixels, kept.tries), (Kind::Picture, &old.pixels, 1));
    assert!(cache::fresh(&kept, now));
    assert!(cache::fresh(&kept, now + 599));
    assert!(!cache::fresh(&kept, now + 600), "tried again in 10 minutes, as a failure");
    assert!(matches!(from_entry(kept.clone()), Got::Picture(_, at) if at == now + 600));
    // Failing again: kept, tried again later each time.
    let later = now + 600;
    let again = settled(Some(kept), Entry { at: later, ..failed.clone() }, later);
    assert_eq!((again.kind, again.tries), (Kind::Picture, 2));
    assert!(cache::fresh(&again, later + 3_599) && !cache::fresh(&again, later + 3_600));
    // Found again: back to a week.
    let found = settled(Some(again), Entry { kind: Kind::Picture, at: later, pixels: vec![2; (SIDE * SIDE * 4) as usize], ..failed.clone() }, later);
    assert_eq!((found.tries, found.at), (0, later));
    // Another tag (the contact changed), or a real none: what the lookup found.
    assert_eq!(settled(Some(Entry { tag: "u".to_owned(), ..old.clone() }), failed.clone(), now), Entry { tries: 1, ..failed.clone() });
    let none = Entry { kind: Kind::None, ..failed };
    assert_eq!(settled(Some(old), none.clone(), now), none);
}

#[test]
fn cache_files_are_named_safely() {
    let dir = std::path::Path::new("cache");
    assert_eq!(cache::logo_path(dir, "con.com"), dir.join("senders").join("logos").join("d-con.com.pic"));
    let a = cache::photo_path(dir, 3, "AAMk..\\../x");
    assert_eq!(a.parent(), Some(dir.join("3").join("photos").as_path()));
    assert_ne!(a, cache::photo_path(dir, 3, "AAMk..\\../y"));
    let g = cache::gravatar_path(dir, "zoe@example.com");
    assert_eq!(g.parent(), Some(dir.join("senders").join("gravatar").as_path()));
    assert_ne!(g, cache::gravatar_path(dir, "bob@example.com"));
    assert_eq!(cache::site_path(dir, "con.com"), dir.join("senders").join("sites").join("d-con.com.pic"));
}

#[test]
fn the_picture_folders_are_the_senders_and_each_accounts_photos() {
    let dir = scratch("folders");
    std::fs::create_dir_all(dir.join("3")).expect("an account's cache");
    std::fs::create_dir_all(dir.join("notes")).expect("another folder");
    std::fs::write(dir.join("4"), b"a file").expect("a file");
    let found = cache::picture_dirs(&dir);
    let senders = dir.join("senders");
    assert_eq!(found, [senders.join("logos"), senders.join("gravatar"), senders.join("sites"), dir.join("3").join("photos")]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn passed_domains_are_remembered_and_forgotten() {
    let now = 1_800_000_000;
    let mut p = Passes::default();
    assert!(!p.passed("example.com", now));
    assert!(p.record("example.com", now));
    assert!(p.passed("example.com", now));
    assert!(!p.record("example.com", now + 60), "seen today: nothing to save");
    assert!(p.record("example.com", now + 2 * 86_400));
    assert!(!p.passed("example.com", now + 2 * 86_400 + cache::KEEP_PASS));
    let dir = scratch("passes");
    let path = dir.join("dmarc.json");
    p.save(&path).expect("saved");
    assert!(Passes::load(&path, now + 3 * 86_400).passed("example.com", now + 3 * 86_400));
    assert!(!Passes::load(&path, now + 400 * 86_400).passed("example.com", now + 3 * 86_400), "too old when read");
    std::fs::write(&path, br#"{"not a domain!":1800000000,"x.example":1800000000}"#).expect("written");
    let read = Passes::load(&path, now);
    assert!(read.passed("x.example", now) && !read.passed("not a domain!", now));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn entries_no_longer_looked_up_are_deleted() {
    let dir = scratch("purge");
    let now = 1_800_000_000;
    let entry = |at: i64| Entry { kind: Kind::None, at, tag: String::new(), pixels: Vec::new(), tries: 0 };
    let fresh = cache::logo_path(&dir, "example.com");
    let old = cache::logo_path(&dir, "old.example");
    let ahead = cache::site_path(&dir, "ahead.example");
    let photo = cache::photo_path(&dir, 3, "gone");
    std::fs::create_dir_all(dir.join("3")).expect("an account's cache");
    cache::write(&fresh, &dir, &entry(now - cache::KEEP)).expect("written");
    cache::write(&old, &dir, &entry(now - cache::PURGE_AFTER - 1)).expect("written");
    cache::write(&ahead, &dir, &entry(now + cache::PURGE_AFTER)).expect("written");
    cache::write(&photo, &dir.join("3"), &entry(now - 2 * cache::PURGE_AFTER)).expect("written");
    let damaged = dir.join("senders").join("gravatar").join("0000000000000000.pic");
    std::fs::create_dir_all(damaged.parent().expect("its folder")).expect("a folder");
    std::fs::write(&damaged, b"MALM").expect("written");
    let writing = dir.join("senders").join("logos").join("d-new.example.pic.tmp");
    std::fs::write(&writing, b"MALM").expect("written");
    // A recent entry of the version before (its picture drawn over white).
    let before = cache::site_path(&dir, "before.example");
    let mut bytes = cache::encode(&entry(now - 60));
    bytes[..8].copy_from_slice(b"MALMPIC1");
    std::fs::create_dir_all(before.parent().expect("its folder")).expect("a folder");
    std::fs::write(&before, &bytes).expect("written");
    // A recent entry of the version just before (no failures in a row): still read, kept.
    let v2 = cache::site_path(&dir, "v2.example");
    std::fs::write(&v2, entry_v2(2, now - 60, "", &[])).expect("written");
    assert_eq!(cache::purge(&dir, now), 5);
    assert!(fresh.is_file(), "still looked up");
    assert!(v2.is_file(), "the version before is still read");
    assert!(!old.exists() && !ahead.exists() && !photo.exists() && !damaged.exists());
    assert!(!before.exists(), "an older version");
    assert!(writing.is_file(), "a file being written is left alone");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the DMARC gate ----

/// A header read for a Gmail account.
fn auth(header: &str) -> Authentication {
    mailalm_safety::authentication(Some(header), &mailalm_safety::Verifier::Gmail)
}

#[test]
fn only_a_dmarc_pass_for_the_from_domain_counts() {
    let pass = auth("mx.google.com; dkim=pass header.i=@example.com; spf=pass smtp.mailfrom=example.com; dmarc=pass (p=REJECT) header.from=example.com");
    assert_eq!(dmarc_of(&pass, "Zoe <zoe@example.com>"), (Some("example.com".to_owned()), Dmarc::Passed));
    assert_eq!(dmarc_of(&pass, "zoe@other.example").1, Dmarc::Unknown, "a pass for another domain");
    let fail = auth("mx.google.com; dmarc=fail (p=REJECT) header.from=example.com");
    assert_eq!(dmarc_of(&fail, "zoe@example.com").1, Dmarc::Failed);
    assert_eq!(dmarc_of(&auth("mx; dmarc=none header.from=example.com"), "zoe@example.com").1, Dmarc::Unknown);
    assert_eq!(dmarc_of(&mailalm_safety::authentication(None, &mailalm_safety::Verifier::Gmail), "zoe@example.com").1, Dmarc::Unknown);
    assert_eq!(dmarc_of(&auth("mx.google.com; dmarc=pass"), "zoe@example.com").1, Dmarc::Passed, "no domain said: the From's");
    // A header Gmail didn't write, or one of mail kept on this PC: nothing is believed (R-1).
    assert_eq!(dmarc_of(&auth("mx.forged.example; dmarc=pass header.from=example.com"), "zoe@example.com").1, Dmarc::Unknown);
    assert_eq!(dmarc_of(&auth("mx.forged.example; dmarc=fail header.from=example.com"), "zoe@example.com").1, Dmarc::Unknown);
    let local = mailalm_safety::authentication(Some("mx.google.com; dmarc=pass header.from=example.com"), &mailalm_safety::Verifier::Nobody);
    assert_eq!(dmarc_of(&local, "zoe@example.com").1, Dmarc::Unknown);
}

#[test]
fn only_a_sender_that_passed_shows_a_picture_out_of_junk() {
    assert!(allowed(Dmarc::Passed, false));
    assert!(!allowed(Dmarc::Failed, false));
    assert!(!allowed(Dmarc::Unknown, false), "not checked: the initials, even for a contact");
    assert!(!allowed(Dmarc::Unchecked, false), "not read yet: as unknown");
    assert!(!allowed(Dmarc::Passed, true), "nothing in Junk");
}

/// A contact's photo too shows only for a message whose sender check passed: a contact forged
/// on a domain without DMARC keeps the initials.
#[test]
fn a_contacts_photo_needs_a_sender_that_passed() {
    let folder = scratch("contact");
    let mut s = Senders::new(folder.clone(), SenderPictures::all_on());
    s.contacts.insert(
        "zoe@example.com".to_owned(),
        vec![Known { account: AccountId(1), id: "c1".to_owned(), tag: "t".to_owned(), origin: ContactOrigin::Own }],
    );
    s.want("zoe@example.com", None, Dmarc::Unknown, false);
    assert!(s.jobs.is_empty(), "unknown: nothing, not even the contact's photo");
    s.slots.insert(Key::Contact(AccountId(1), "c1".to_owned()), Slot { texture: None, busy: false, done: true, again_at: i64::MAX, ..Slot::default() });
    assert_eq!(s.picture("zoe@example.com", None, Dmarc::Unknown, false), None);
    s.slots.clear();
    s.want("zoe@example.com", None, Dmarc::Passed, false);
    assert!(matches!(s.jobs.front(), Some(Job::Cached { key: Key::Contact(AccountId(1), id), .. }) if id == "c1"), "passed: the contact's photo first");
    let _ = std::fs::remove_dir_all(&folder);
}

/// An empty folder of its own for a test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mailalm-senders-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    dir
}

fn key(uid: u32) -> MessageKey {
    MessageKey { account: AccountId(1), folder: "INBOX".to_owned(), uid }
}

#[test]
fn the_internet_is_asked_only_for_a_message_that_passed() {
    let dir = scratch("gate");
    let mut s = Senders::new(dir.clone(), SenderPictures::all_on());
    // Not verified, or failed in the list: nothing is asked (and there is no contact).
    s.want("zoe@example.com", None, Dmarc::Unknown, false);
    s.want("zoe@example.com", None, Dmarc::Failed, false);
    assert!(s.jobs.is_empty());
    // A message read fails: what the list says of it no longer counts.
    s.message_read(&key(1), &auth("mx.google.com; dmarc=fail header.from=example.com"), "zoe@example.com", false);
    s.want("zoe@example.com", Some(&key(1)), Dmarc::Passed, false);
    assert!(s.jobs.is_empty());
    // A message naming several senders fails, even with a pass (MSG-2).
    s.message_read(&key(4), &auth("mx.google.com; dmarc=pass header.from=example.com"), "zoe@example.com", true);
    s.want("zoe@example.com", Some(&key(4)), Dmarc::Passed, false);
    assert!(s.jobs.is_empty(), "several senders");
    assert_eq!(s.seen.get(&key(4)), Some(&Dmarc::Failed));
    // In Junk: nothing, even passed.
    s.want("zoe@example.com", None, Dmarc::Passed, true);
    assert!(s.jobs.is_empty(), "nothing in Junk");
    // A message read passes: the domain is remembered (on disk too); its Gravatar is asked first.
    s.message_read(&key(2), &auth("mx.google.com; dmarc=pass header.from=example.com"), "zoe@example.com", false);
    assert!(dir.join("senders").join("dmarc.json").is_file());
    s.want("zoe@example.com", Some(&key(2)), Dmarc::Unknown, false);
    assert_eq!(s.jobs.len(), 1);
    assert_eq!(s.jobs[0].key(), &Key::Gravatar("zoe@example.com".to_owned()));
    assert_eq!(s.picture("zoe@example.com", Some(&key(2)), Dmarc::Unknown, false), None, "not found yet");
    s.want("zoe@example.com", Some(&key(2)), Dmarc::Unknown, false);
    assert_eq!(s.jobs.len(), 1, "under way: not asked twice");
    // No Gravatar picture: the next source, the domain's logo.
    s.slots.insert(Key::Gravatar("zoe@example.com".to_owned()), Slot { texture: None, busy: false, done: true, again_at: i64::MAX, ..Slot::default() });
    s.want("zoe@example.com", Some(&key(2)), Dmarc::Unknown, false);
    assert_eq!(s.jobs.len(), 2);
    assert_eq!(s.jobs[1].key(), &Key::Domain("example.com".to_owned()));
    // A pass the list saw counts as one read: the domain is remembered (its logo comes after the
    // Gravatar picture asked now).
    s.want("Bob@Other.example", None, Dmarc::Passed, false);
    assert_eq!(s.jobs.len(), 3);
    assert_eq!(s.jobs[2].key(), &Key::Gravatar("bob@other.example".to_owned()));
    assert!(s.passes.passed("other.example", crate::time::now()));
    // Off: nothing more is recorded or asked.
    s.set_choice(SenderPictures { on: false, ..SenderPictures::all_on() });
    assert!(s.jobs.is_empty());
    s.message_read(&key(3), &auth("mx.google.com; dmarc=pass header.from=third.example"), "a@third.example", false);
    s.want("a@third.example", None, Dmarc::Passed, false);
    assert!(s.jobs.is_empty() && !s.seen.contains_key(&key(3)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_sources_come_in_order_each_with_its_switch() {
    let now = 1_800_000_000;
    let folder = scratch("order");
    let mut s = Senders::new(folder.clone(), SenderPictures::all_on());
    let known = |account: u32, id: &str, origin| Known { account: AccountId(account), id: id.to_owned(), tag: format!("t-{id}"), origin };
    s.contacts.insert(
        "zoe@example.com".to_owned(),
        vec![known(1, "own", ContactOrigin::Own), known(2, "other", ContactOrigin::Other), known(2, "dir", ContactOrigin::Directory)],
    );
    s.passes.record("example.com", now);
    let keys = |s: &Senders, address: &str, internet: bool| s.sources(address, internet, now).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
    let own = Key::Contact(AccountId(1), "own".to_owned());
    let other = Key::Contact(AccountId(2), "other".to_owned());
    let dir = Key::Contact(AccountId(2), "dir".to_owned());
    let logo = Key::Domain("example.com".to_owned());
    let gravatar = Key::Gravatar("zoe@example.com".to_owned());
    let site = Key::Site("example.com".to_owned(), true);
    // eM Client's order: own contacts and the directory, Gravatar, BIMI, the website, and the
    // "Other contacts" last.
    assert_eq!(keys(&s, "zoe@example.com", true), [own.clone(), dir.clone(), gravatar.clone(), logo.clone(), site.clone(), other.clone()]);
    assert_eq!(keys(&s, "zoe@example.com", false), [own.clone(), dir.clone(), other.clone()], "the internet not allowed");
    assert_eq!(s.sources("zoe@example.com", true, now)[4].1, "5+elsewhere", "a website icon looked up with the icons elsewhere");
    assert_eq!(s.sources("zoe@example.com", true, now)[0].1, "t-own", "a contact's tag");
    // Without the icons elsewhere: a lookup of its own, with its own tag.
    s.set_choice(SenderPictures { website_elsewhere: false, ..SenderPictures::all_on() });
    assert_eq!(s.sources("zoe@example.com", true, now)[4], (Key::Site("example.com".to_owned(), false), "5".to_owned()));
    // A new install: the photos of the user's accounts only, nothing from the internet.
    s.set_choice(SenderPictures::default());
    assert_eq!(keys(&s, "zoe@example.com", true), [own.clone(), dir.clone(), other.clone()], "a new install");
    s.set_choice(SenderPictures::all_on());
    // Each switch leaves its source out.
    s.set_choice(SenderPictures { contacts: false, gravatar: false, ..SenderPictures::all_on() });
    assert_eq!(keys(&s, "zoe@example.com", true), [dir, logo, site]);
    s.set_choice(SenderPictures { directory: false, bimi: false, website: false, ..SenderPictures::all_on() });
    assert_eq!(keys(&s, "zoe@example.com", true), [own, gravatar, other]);
    // A public mail service's sender: no website icon; a domain that never passed: no logo.
    s.set_choice(SenderPictures::all_on());
    assert_eq!(keys(&s, "ann@gmail.com", true), [Key::Gravatar("ann@gmail.com".to_owned())]);
    // A subdomain (one for each recipient, say): its organization's logo and site, never its own
    // name's; a public suffix: nothing from the internet.
    assert_eq!(
        keys(&s, "a@r1234.news.example.com", true),
        [Key::Gravatar("a@r1234.news.example.com".to_owned()), Key::Domain("example.com".to_owned()), Key::Site("example.com".to_owned(), true)]
    );
    assert!(keys(&s, "a@github.io", true).is_empty());
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn public_mail_services_keep_their_initials() {
    for org in ["gmail.com", "Outlook.COM.", "hotmail.fr", "live.ca", "yahoo.co.uk", "gmx.de", "videotron.ca", "bell.net", "icloud.com", "proton.me"] {
        assert!(public_mail(org), "{org}");
    }
    for org in ["example.com", "desjardins.com", "bell.ca", "hydroquebec.com", "bbc.co.uk"] {
        assert!(!public_mail(org), "{org}");
    }
}

#[test]
fn forgetting_all_pictures_deletes_them_only() {
    let dir = scratch("forget");
    let mut s = Senders::new(dir.clone(), SenderPictures::all_on());
    let picture = Entry { kind: Kind::Picture, at: 1_800_000_000, tag: String::new(), pixels: vec![9; (SIDE * SIDE * 4) as usize], tries: 0 };
    let none = Entry { kind: Kind::None, at: 1_800_000_000, tag: String::new(), pixels: Vec::new(), tries: 0 };
    cache::write(&cache::logo_path(&dir, "example.com"), &dir, &picture).expect("written");
    cache::write(&cache::gravatar_path(&dir, "zoe@example.com"), &dir, &picture).expect("written");
    cache::write(&cache::site_path(&dir, "example.com"), &dir, &none).expect("written");
    std::fs::create_dir_all(dir.join("3")).expect("an account's cache");
    cache::write(&cache::photo_path(&dir, 3, "c1"), &dir.join("3"), &picture).expect("written");
    s.message_read(&key(1), &auth("mx.google.com; dmarc=pass header.from=example.com"), "zoe@example.com", false);
    let k = s.kept();
    assert_eq!(k.pictures, 3, "the entry saying there is none is not a picture");
    assert!(k.bytes >= 3 * u64::from(SIDE * SIDE * 4));
    s.slots.insert(Key::Domain("example.com".to_owned()), Slot { texture: None, busy: false, done: true, again_at: i64::MAX, ..Slot::default() });
    s.forget_all().expect("forgotten");
    assert!(s.slots.is_empty() && s.jobs.is_empty());
    assert_eq!(s.epoch, 1, "what a lookup under way brings is dropped");
    assert_eq!(s.kept(), Kept::default());
    assert!(!cache::site_path(&dir, "example.com").exists());
    assert!(dir.join("senders").join("dmarc.json").is_file(), "the domains that passed stay");
    assert!(dir.join("3").is_dir(), "the account's cache stays");
    // Nothing kept: forgetting again is not an error.
    s.forget_all().expect("forgotten again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A source turned off has its lookups waiting dropped, their slots freed; turned on again, they
/// are looked up when wanted.
#[test]
fn turning_a_source_off_drops_its_lookups_waiting() {
    let folder = scratch("switch");
    let mut s = Senders::new(folder.clone(), SenderPictures::all_on());
    s.message_read(&key(1), &auth("mx.google.com; dmarc=pass header.from=example.com"), "zoe@example.com", false);
    s.want("zoe@example.com", Some(&key(1)), Dmarc::Unknown, false);
    assert_eq!(s.jobs.len(), 1, "Gravatar first");
    s.set_choice(SenderPictures { gravatar: false, ..SenderPictures::all_on() });
    assert!(s.jobs.is_empty(), "nothing more goes to Gravatar");
    let gravatar = Key::Gravatar("zoe@example.com".to_owned());
    assert!(s.slots.get(&gravatar).is_some_and(|slot| !slot.busy && !slot.done));
    assert!(!s.source_on(&gravatar) && s.source_on(&Key::Domain("example.com".to_owned())));
    // The next source is asked instead.
    s.want("zoe@example.com", Some(&key(1)), Dmarc::Unknown, false);
    assert_eq!(s.jobs.iter().map(|j| j.key().clone()).collect::<Vec<_>>(), [Key::Domain("example.com".to_owned())]);
    // A contact unknown (or whose kind is off) is off.
    assert!(!s.source_on(&Key::Contact(AccountId(1), "nobody".to_owned())));
    let _ = std::fs::remove_dir_all(&folder);
}

/// The switch of the icons a website declares elsewhere: moved either way, the site lookups
/// waiting made the other way are dropped, and the site is looked up again the new way (a lookup
/// of its own, under its own tag); off with the website's icon, it asks nothing.
#[test]
fn moving_the_icons_elsewhere_switch_looks_again() {
    let folder = scratch("elsewhere");
    let only_site = SenderPictures { bimi: false, gravatar: false, ..SenderPictures::all_on() };
    let mut s = Senders::new(folder.clone(), only_site);
    let with = Key::Site("example.com".to_owned(), true);
    let without = Key::Site("example.com".to_owned(), false);
    let waiting = |s: &Senders| s.jobs.iter().map(|j| j.key().clone()).collect::<Vec<_>>();
    s.want("zoe@example.com", None, Dmarc::Passed, false);
    assert_eq!(waiting(&s), [with.clone()]);
    assert!(s.source_on(&with) && !s.source_on(&without));
    // Off: the lookup waiting is dropped, its slot freed; the site is looked up without them.
    s.set_choice(SenderPictures { website_elsewhere: false, ..only_site });
    assert!(s.jobs.is_empty(), "the lookup with the icons elsewhere is dropped");
    assert!(s.slots.get(&with).is_some_and(|slot| !slot.busy));
    assert!(!s.source_on(&with) && s.source_on(&without));
    s.want("zoe@example.com", None, Dmarc::Passed, false);
    assert_eq!(waiting(&s), [without.clone()]);
    // On again, though the lookup without them had found none: looked up again with them.
    s.jobs.clear();
    s.slots.insert(without.clone(), Slot { texture: None, busy: false, done: true, again_at: i64::MAX, ..Slot::default() });
    s.set_choice(only_site);
    s.want("zoe@example.com", None, Dmarc::Passed, false);
    assert_eq!(waiting(&s), [with.clone()]);
    // The website's icon off: neither way is on.
    s.set_choice(SenderPictures { website: false, ..only_site });
    assert!(s.jobs.is_empty() && !s.source_on(&with) && !s.source_on(&without));
    let _ = std::fs::remove_dir_all(&folder);
}

/// Once every picture is forgotten, or pictures are turned off, a lookup under way writes nothing
/// to the cache.
#[test]
fn a_lookup_under_way_writes_nothing_once_forgotten_or_off() {
    let folder = scratch("gate-write");
    std::fs::create_dir_all(folder.join("3")).expect("an account's cache");
    let mut s = Senders::new(folder.clone(), SenderPictures::all_on());
    let photo = |id: &str| Job::Photo {
        key: Key::Contact(AccountId(3), id.to_owned()),
        path: cache::photo_path(&folder, 3, id),
        within: folder.join("3"),
        tag: "t".to_owned(),
        result: Ok(None),
    };
    let (gate, before) = (s.gate.clone(), s.epoch);
    let _ = run(photo("a"), 1_800_000_000, &gate, before);
    assert!(cache::photo_path(&folder, 3, "a").is_file(), "written while current");
    s.forget_all().expect("forgotten");
    let _ = run(photo("b"), 1_800_000_000, &gate, before);
    assert!(!cache::photo_path(&folder, 3, "b").exists(), "nothing written after forgetting");
    let now = s.epoch;
    s.set_choice(SenderPictures { on: false, ..SenderPictures::all_on() });
    let _ = run(photo("c"), 1_800_000_000, &gate, now);
    assert!(!cache::photo_path(&folder, 3, "c").exists(), "nothing written once off");
    assert_eq!(s.epoch, 2);
    let _ = std::fs::remove_dir_all(&folder);
}

// ---- the pictures ----

#[test]
fn a_picture_is_cut_to_a_disc() {
    let px = disc(vec![255; (SIDE * SIDE * 4) as usize]);
    let alpha = |x: u32, y: u32| px[((y * SIDE + x) * 4 + 3) as usize];
    assert_eq!(alpha(0, 0), 0);
    assert_eq!(alpha(SIDE - 1, SIDE - 1), 0);
    assert_eq!(alpha(SIDE / 2, SIDE / 2), 255);
    assert_eq!(alpha(SIDE / 2, 1), 255, "the top of the disc");
}

#[test]
fn a_logo_is_drawn_on_transparency_in_its_disc() {
    let px = logo_pixels(br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x="0" y="0" width="10" height="5" fill="#ff0000"/></svg>"##).expect("a logo");
    let at = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * SIDE + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    assert_eq!(at(SIDE / 2, SIDE / 4), [255, 0, 0, 255]);
    assert_eq!(at(SIDE / 2, SIDE * 3 / 4)[3], 0, "transparent where it draws nothing: the line shows");
    assert_eq!(at(0, 0)[3], 0);
    assert!(logo_pixels(b"<html></html>").is_none());
}

#[test]
fn a_contact_photo_is_a_checked_picture_squared() {
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 0, 255, 255])))
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("a PNG");
    let px = photo_pixels(&png).expect("a photo");
    assert_eq!(px.len(), (SIDE * SIDE * 4) as usize);
    let centre = (((SIDE / 2) * SIDE + SIDE / 2) * 4) as usize;
    assert_eq!(&px[centre..centre + 4], &[0, 0, 255, 255]);
    assert!(photo_pixels(b"not a picture").is_none());
    let mut bmp = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 4)).write_to(&mut Cursor::new(&mut bmp), image::ImageFormat::Bmp).expect("a BMP");
    assert!(photo_pixels(&bmp).is_none(), "PNG, JPEG or GIF only");
    assert!(photo_pixels(&vec![0; MAX_PHOTO_BYTES + 1]).is_none());
}

#[test]
fn a_transparent_edge_keeps_its_colour_when_scaled() {
    // A favicon: its left half red, its right half transparent (saved as black, as many are).
    let half = image::RgbaImage::from_fn(16, 16, |x, _| if x < 8 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 0, 0]) });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(half).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).expect("a PNG");
    let px = icon_pixels(&png).expect("an icon");
    let y = SIDE / 2;
    let mut edge = 0;
    for x in 0..SIDE {
        let i = ((y * SIDE + x) * 4) as usize;
        let (rgb, a) = (&px[i..i + 3], px[i + 3]);
        if a > 0 {
            // Red, however transparent: no black fringe.
            assert!(rgb[0] >= 250 && rgb[1] == 0 && rgb[2] == 0, "{rgb:?} at {x}");
        }
        if a > 0 && a < 255 {
            edge += 1;
        }
    }
    assert!(edge > 0, "its edge, partly transparent");
}

/// A picture, as a file of `format`.
fn file(picture: image::RgbaImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(picture).write_to(&mut Cursor::new(&mut out), format).expect("a picture");
    out
}

/// A picture of one colour, `w` by `h`, as a file of `format`.
fn one_colour(w: u32, h: u32, colour: [u8; 4], format: image::ImageFormat) -> Vec<u8> {
    file(image::RgbaImage::from_pixel(w, h, image::Rgba(colour)), format)
}

/// A picture of one colour with a black mark (a sixteenth of its middle square, in that square's
/// lower right quarter, away from its middle but inside the disc it shows), `w` by `h`, as a file
/// of `format`: an icon.
fn marked(w: u32, h: u32, colour: [u8; 4], format: image::ImageFormat) -> Vec<u8> {
    let s = w.min(h);
    let (x0, y0) = (w / 2 + s / 8, h / 2 + s / 8);
    let mark = |x: u32, y: u32| (x0..x0 + s / 4).contains(&x) && (y0..y0 + s / 4).contains(&y);
    file(image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(if mark(x, y) { [0, 0, 0, 255] } else { colour })), format)
}

#[test]
fn a_website_icon_is_drawn_on_transparency_in_its_disc() {
    let at = |px: &[u8], x: u32, y: u32| -> [u8; 4] {
        let i = ((y * SIDE + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    // A small icon: twice its size in the middle, transparent around it.
    let px = icon_pixels(&marked(16, 16, [255, 0, 0, 255], image::ImageFormat::Png)).expect("an icon");
    assert_eq!(px.len(), (SIDE * SIDE * 4) as usize);
    assert_eq!(at(&px, SIDE / 2, SIDE / 2), [255, 0, 0, 255]);
    assert_eq!(at(&px, SIDE / 2, 20)[3], 0, "transparent around it");
    assert_eq!(at(&px, 0, 0)[3], 0, "cut to a disc");
    // A favicon.ico.
    let px = icon_pixels(&marked(32, 32, [0, 128, 0, 255], image::ImageFormat::Ico)).expect("an ICO");
    assert_eq!(at(&px, SIDE / 2, SIDE / 2), [0, 128, 0, 255]);
    // A large one fills the disc, its middle square kept.
    let px = icon_pixels(&marked(200, 100, [0, 0, 255, 255], image::ImageFormat::Png)).expect("a large icon");
    assert_eq!(at(&px, SIDE / 2, 4), [0, 0, 255, 255]);
    // Too small, not a picture MailALM takes, not a picture.
    assert!(icon_pixels(&marked(4, 4, [255, 0, 0, 255], image::ImageFormat::Png)).is_none());
    assert!(icon_pixels(&marked(16, 16, [255, 0, 0, 255], image::ImageFormat::Bmp)).is_none(), "no BMP");
    assert!(icon_pixels(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>").is_none(), "an SVG that draws nothing");
    // An SVG served as an icon (as a maker's `/favicon`): drawn by the BIMI logos' reader, filling the disc.
    let maker = br##"<?xml version="1.0" encoding="utf-8"?><!-- Generator: Adobe Illustrator -->
<svg version="1.1" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144" xml:space="preserve">
<style type="text/css">.st0{fill-rule:evenodd;clip-rule:evenodd;fill:#27348B;}</style>
<path class="st0" d="M0,0v144h144V0H0z M40,40h64v64h-64z"/></svg>"##;
    let px = icon_pixels(maker).expect("an SVG icon");
    assert_eq!(at(&px, 20, SIDE / 2), [0x27, 0x34, 0x8b, 255], "its colour from the style sheet");
    assert_eq!(at(&px, SIDE / 2, SIDE / 2)[3], 0, "the hole of the even-odd rule, transparent");
    assert_eq!(at(&px, 0, 0)[3], 0, "cut to a disc");
    assert!(icon_pixels(b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"><script>alert(1)</script></svg>").is_none(), "a script draws nothing");
    assert!(icon_pixels(b"<html></html>").is_none());
}

/// A website icon of a single colour filling its square says nothing of the sender: none.
#[test]
fn a_plain_square_is_no_icon() {
    let white = [255, 255, 255, 255];
    // The site seen: a 32-pixel favicon, all white, drawn at twice its size.
    assert!(icon_pixels(&one_colour(32, 32, white, image::ImageFormat::Ico)).is_none(), "a white favicon.ico");
    assert!(icon_pixels(&one_colour(64, 64, white, image::ImageFormat::Png)).is_none(), "a white square");
    assert!(icon_pixels(&one_colour(180, 180, [0, 51, 153, 255], image::ImageFormat::Png)).is_none(), "an apple-touch-icon of one colour");
    assert!(icon_pixels(&one_colour(48, 48, white, image::ImageFormat::Jpeg)).is_none(), "a JPEG, its noise within the tolerance");
    // Nearly one colour: a gradient too faint to see, a speck of another colour.
    let faint = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([240 + ((x + y) % 16) as u8, 240, 240, 255]));
    assert!(icon_pixels(&file(faint, image::ImageFormat::Png)).is_none(), "a faint gradient");
    let speck = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba(if (30..34).contains(&x) && (30..34).contains(&y) { [255, 0, 0, 255] } else { white }));
    assert!(icon_pixels(&file(speck, image::ImageFormat::Png)).is_none(), "a speck of 0.4 %, in its middle");
    // A square of one colour with its corners rounded, transparent around them.
    let rounded = image::RgbaImage::from_fn(64, 64, |x, y| {
        let (dx, dy) = (x.min(63 - x), y.min(63 - y));
        let corner = dx < 8 && dy < 8 && (8 - dx) * (8 - dx) + (8 - dy) * (8 - dy) > 64;
        image::Rgba(if corner { [0, 0, 0, 0] } else { white })
    });
    assert!(icon_pixels(&file(rounded, image::ImageFormat::Png)).is_none(), "rounded corners");
    // Nothing to see.
    assert!(icon_pixels(&one_colour(32, 32, [255, 0, 0, 0], image::ImageFormat::Png)).is_none(), "all transparent");
    // An SVG that fills its square with one colour, but for a hole of 0.7 % (about 1 % of what
    // its disc shows).
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><path fill-rule="evenodd" fill="#27348B" d="M0,0v144h144V0H0z M100,40h12v12h-12z"/></svg>"##;
    assert!(icon_pixels(svg).is_none(), "an SVG square of one colour");
    // Only a website's icon is judged so: a BIMI logo, a contact's photo or a Gravatar picture
    // of one colour is kept.
    assert!(logo_pixels(svg).is_some(), "a BIMI logo");
    assert!(photo_pixels(&one_colour(64, 64, white, image::ImageFormat::Png)).is_some(), "a photo");
}

/// A shape of one colour on transparency is an icon (a monochrome logo, a letter); so is a square
/// with a mark of another colour, or with a glyph cut out of it.
#[test]
fn a_shape_or_a_square_with_a_mark_is_an_icon() {
    let at = |px: &[u8], x: u32, y: u32| -> [u8; 4] {
        let i = ((y * SIDE + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    // A black ring on transparency (a monochrome logo).
    let ring = image::RgbaImage::from_fn(64, 64, |x, y| {
        let (dx, dy) = (x as i32 - 32, y as i32 - 32);
        let d = dx * dx + dy * dy;
        image::Rgba(if (14 * 14..=28 * 28).contains(&d) { [0, 0, 0, 255] } else { [0, 0, 0, 0] })
    });
    let px = icon_pixels(&file(ring, image::ImageFormat::Png)).expect("a ring");
    assert_eq!(at(&px, SIDE / 2, SIDE / 2)[3], 0, "its middle transparent");
    // A white letter on transparency: white as the square seen, but a shape.
    let letter = image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba(if (4..10).contains(&x) || (22..28).contains(&x) || (14..18).contains(&y) { [255, 255, 255, 255] } else { [0, 0, 0, 0] }));
    assert!(icon_pixels(&file(letter, image::ImageFormat::Png)).is_some(), "a white H");
    // A colour square with a glyph cut out of it (a fifth of it transparent).
    let cut = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba(if (18..46).contains(&x) && (18..46).contains(&y) { [0, 0, 0, 0] } else { [0, 51, 153, 255] }));
    assert!(icon_pixels(&file(cut, image::ImageFormat::Png)).is_some(), "a cut-out glyph");
    // A white square with a small coloured logo (3 % of it).
    let logo = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba(if (28..39).contains(&x) && (28..39).contains(&y) { [200, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let px = icon_pixels(&file(logo, image::ImageFormat::Png)).expect("a logo on white");
    assert_eq!(at(&px, SIDE / 2, SIDE / 2), [200, 0, 0, 255]);
    // Two colours, half and half.
    let halves = image::RgbaImage::from_fn(16, 16, |x, _| image::Rgba(if x < 8 { [255, 255, 255, 255] } else { [0, 128, 0, 255] }));
    assert!(icon_pixels(&file(halves, image::ImageFormat::Png)).is_some(), "two colours");
}

/// A square of one colour, `side` pixels, with the corners of a rounding of `radius` pixels
/// transparent (none for 0), and transparent where `hole` says: raw RGBA pixels.
fn rounded_square(side: u32, radius: u32, colour: [u8; 4], hole: impl Fn(u32, u32) -> bool) -> image::RgbaImage {
    image::RgbaImage::from_fn(side, side, |x, y| {
        let (dx, dy) = (x.min(side - 1 - x), y.min(side - 1 - y));
        let r = radius as f32;
        let (ox, oy) = (r - dx as f32 - 0.5, r - dy as f32 - 0.5);
        let corner = dx < radius && dy < radius && ox * ox + oy * oy > r * r;
        image::Rgba(if corner || hole(x, y) { [0, 0, 0, 0] } else { colour })
    })
}

/// What a plain square is, judged on what its disc shows: a white square, or one of one colour
/// with its corners rounded (outside the disc), whatever its rounding; a pill of one colour, in
/// the ellipse of a rectangle that isn't square; nothing solid at all. A square with a mark of
/// 5 % cut out of it (transparent inside the disc), a letter on transparency, aren't.
#[test]
fn plain_judges_what_the_disc_shows() {
    let white = [255, 255, 255, 255];
    let blue = [0x27, 0x34, 0x8b, 255];
    let none = |_: u32, _: u32| false;
    assert!(plain(image::RgbaImage::from_pixel(40, 40, image::Rgba(white)).as_raw(), 40, 40), "a white square");
    for radius in [0, 8, 16, 32] {
        let square = rounded_square(64, radius, blue, none);
        assert!(plain(square.as_raw(), 64, 64), "rounded by {radius}");
    }
    // A mark of 4.8 % of the square cut out, off its middle, inside its disc.
    let hole = |x: u32, y: u32| (36..50).contains(&x) && (14..28).contains(&y);
    let cut = rounded_square(64, 0, blue, hole);
    assert!(!plain(cut.as_raw(), 64, 64), "a mark cut out");
    assert!(!plain(rounded_square(64, 12, blue, hole).as_raw(), 64, 64), "a mark cut out of a rounded square");
    // A white letter on transparency.
    let letter = image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba(if (4..10).contains(&x) || (22..28).contains(&x) || (14..18).contains(&y) { white } else { [0, 0, 0, 0] }));
    assert!(!plain(letter.as_raw(), 32, 32), "a letter");
    // A pill, 80 by 40, its ends round: the ellipse inscribed in it is all of its colour.
    let pill = |hole: &dyn Fn(u32, u32) -> bool| {
        image::RgbaImage::from_fn(80, 40, |x, y| {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5 - 20.0);
            let end = (px < 20.0 && (px - 20.0).powi(2) + py * py > 400.0) || (px > 60.0 && (px - 60.0).powi(2) + py * py > 400.0);
            image::Rgba(if end || hole(x, y) { [0, 0, 0, 0] } else { blue })
        })
    };
    assert!(plain(pill(&|_: u32, _: u32| false).as_raw(), 80, 40), "a pill of one colour");
    assert!(!plain(pill(&|x: u32, y: u32| (34..46).contains(&x) && (14..26).contains(&y)).as_raw(), 80, 40), "a pill with a mark cut out");
    // Nothing solid.
    assert!(plain(image::RgbaImage::new(16, 16).as_raw(), 16, 16), "all transparent");
}

/// A website icon of one colour with its mark cut out (a full square of one colour with a swoosh
/// of 5 % transparent, as a site's SVG favicon draws it with the even-odd rule) is a picture, not
/// a plain square; a rounded square of one colour, a white one, still are none.
#[test]
fn a_mark_cut_out_of_a_square_is_an_icon() {
    let blue = [0x27, 0x34, 0x8b, 255];
    // The SVG: 144 by 144, a hole of 32 by 32 (4.9 %) off its middle.
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><path fill-rule="evenodd" fill="#27348B" d="M0,0v144h144V0H0z M88,40h32v32h-32z"/></svg>"##;
    let px = icon_pixels(svg).expect("a square with its mark cut out");
    let at = |x: u32, y: u32| px[((y * SIDE + x) * 4 + 3) as usize];
    assert_eq!(at(SIDE / 2, SIDE / 2), 255, "its colour");
    assert_eq!(at(104 * SIDE / 144, 56 * SIDE / 144), 0, "its mark, transparent");
    // The same as pixels, a small favicon and an apple-touch-icon.
    let hole = |side: u32| move |x: u32, y: u32| (side * 9 / 16..side * 25 / 32).contains(&x) && (side * 7 / 32..side * 7 / 16).contains(&y);
    for side in [32, 180] {
        let cut = rounded_square(side, 0, blue, hole(side));
        assert!(icon_pixels(&file(cut, image::ImageFormat::Png)).is_some(), "a mark cut out, {side} pixels");
        let rounded = rounded_square(side, side / 5, blue, |_, _| false);
        assert!(icon_pixels(&file(rounded, image::ImageFormat::Png)).is_none(), "a rounded square of one colour, {side} pixels");
    }
    assert!(icon_pixels(&one_colour(64, 64, [255, 255, 255, 255], image::ImageFormat::Png)).is_none(), "a white square");
}

/// What a fake website answers, by `host` and `path` (`/` for its home page), and what was asked.
struct FakeSite {
    answers: HashMap<(String, String), Result<Option<Vec<u8>>, ()>>,
    asked: Vec<String>,
}

impl FakeSite {
    fn new(answers: Vec<(&str, &str, Result<Option<Vec<u8>>, ()>)>) -> FakeSite {
        FakeSite { answers: answers.into_iter().map(|(h, p, a)| ((h.to_owned(), p.to_owned()), a)).collect(), asked: Vec::new() }
    }

    /// What `host` answers for `path`: a 404 for what it doesn't have; `Err`, a network failure.
    /// An icon asked as one hosted elsewhere is noted `elsewhere <host><path>`.
    fn answer(&mut self, host: &str, path: &str, elsewhere: bool) -> Result<Option<Vec<u8>>, NetError> {
        self.asked.push(if elsewhere { format!("elsewhere {host}{path}") } else { format!("{host}{path}") });
        match self.answers.get(&(host.to_owned(), path.to_owned())) {
            Some(Ok(a)) => Ok(a.clone()),
            Some(Err(())) => Err(NetError::Io("timed out".to_owned())),
            None => Ok(None),
        }
    }

    /// The site's icon looked up with `time` for each name, without the icons elsewhere.
    fn look_up(&mut self, time: Duration) -> (Kind, Vec<u8>) {
        self.look_up_with(time, false)
    }

    /// The site's icon looked up with `time` for each name, with the icons its home page
    /// declares on another domain when `elsewhere`.
    fn look_up_with(&mut self, time: Duration, elsewhere: bool) -> (Kind, Vec<u8>) {
        let site = std::cell::RefCell::new(self);
        site_icon(
            "example.com",
            time,
            elsewhere,
            |host: &str, path: &str, off_site: bool| site.borrow_mut().answer(host, path, off_site),
            |host: &str| site.borrow_mut().answer(host, "/", false),
        )
    }
}

/// An icon the home page declares on another domain (a CDN, as a site builder's): asked only
/// when the user allows it, as one hosted elsewhere, after every icon on the site that page
/// declares, at most two, each once in a lookup; the white favicon.ico still passed over.
#[test]
fn an_icon_declared_elsewhere_is_asked_only_when_allowed() {
    let white = one_colour(32, 32, [255, 255, 255, 255], image::ImageFormat::Ico);
    let colour = marked(16, 16, [0, 51, 153, 255], image::ImageFormat::Ico);
    let page = br#"<html><head><link rel="icon" type="image/x-icon" href="https://cdn.builder.example/40446ade/site_favicon_16.ico"/>
        <link rel="icon" href="https://two.cdn.example/b.ico"><link rel="icon" href="https://three.cdn.example/c.ico"><link rel="icon" href="/own.png"></head>"#
        .to_vec();
    let answers = || {
        vec![
            ("example.com", "/favicon.ico", Ok(Some(white.clone()))),
            ("example.com", "/", Ok(Some(page.clone()))),
            ("www.example.com", "/", Ok(Some(page.clone()))),
            ("cdn.builder.example", "/40446ade/site_favicon_16.ico", Ok(Some(colour.clone()))),
        ]
    };
    // Off: never asked of the CDN; nothing found.
    let mut site = FakeSite::new(answers());
    assert_eq!(site.look_up_with(NAME_TIME, false), (Kind::None, Vec::new()));
    assert!(site.asked.iter().all(|a| !a.contains("cdn")), "{:?}", site.asked);
    // On: the site's own icons first, then the CDN's, as one hosted elsewhere.
    let mut site = FakeSite::new(answers());
    let (kind, px) = site.look_up_with(NAME_TIME, true);
    assert_eq!(kind, Kind::Picture);
    assert_eq!(px, icon_pixels(&colour).expect("the CDN's icon"));
    assert_eq!(
        site.asked,
        [
            "example.com/apple-touch-icon.png",
            "example.com/favicon.ico",
            "example.com/",
            "example.com/own.png",
            "elsewhere cdn.builder.example/40446ade/site_favicon_16.ico"
        ]
    );
    // Nothing anywhere: at most two of the CDNs' icons, each asked once though both pages name it.
    let mut site = FakeSite::new(vec![("example.com", "/", Ok(Some(page.clone()))), ("www.example.com", "/", Ok(Some(page.clone())))]);
    assert_eq!(site.look_up_with(NAME_TIME, true).0, Kind::None);
    let elsewhere: Vec<&String> = site.asked.iter().filter(|a| a.starts_with("elsewhere ")).collect();
    assert_eq!(elsewhere, ["elsewhere cdn.builder.example/40446ade/site_favicon_16.ico", "elsewhere two.cdn.example/b.ico"]);
    assert_eq!(site.asked.iter().filter(|a| a.ends_with("/own.png")).count(), 2, "the site's own, on each name");
}

/// A plain icon is passed over: the next path, the `www.` name, the home page's icons; only
/// when every one is plain, none (the initials).
#[test]
fn a_plain_icon_is_passed_over_for_the_next() {
    let white = one_colour(32, 32, [255, 255, 255, 255], image::ImageFormat::Ico);
    let colour = marked(32, 32, [0, 51, 153, 255], image::ImageFormat::Png);
    let page = br#"<html><head><link rel="icon" href="/brand.png"></head>"#.to_vec();
    // The favicon.ico white, the icon the home page declares in colour (as eM Client shows it).
    let mut site = FakeSite::new(vec![
        ("example.com", "/favicon.ico", Ok(Some(white.clone()))),
        ("example.com", "/", Ok(Some(page.clone()))),
        ("example.com", "/brand.png", Ok(Some(colour.clone()))),
    ]);
    let (kind, px) = site.look_up(NAME_TIME);
    assert_eq!(kind, Kind::Picture);
    assert_eq!(px, icon_pixels(&colour).expect("the colour icon"));
    assert_eq!(site.asked, ["example.com/apple-touch-icon.png", "example.com/favicon.ico", "example.com/", "example.com/brand.png"]);
    // White at the site, in colour at its `www.` name.
    let mut site = FakeSite::new(vec![
        ("example.com", "/apple-touch-icon.png", Ok(Some(white.clone()))),
        ("example.com", "/favicon.ico", Ok(Some(white.clone()))),
        ("www.example.com", "/apple-touch-icon.png", Ok(Some(colour.clone()))),
    ]);
    assert_eq!(site.look_up(NAME_TIME).0, Kind::Picture);
    assert_eq!(site.asked.last().map(String::as_str), Some("www.example.com/apple-touch-icon.png"));
    // Every one plain: none, after every candidate was asked.
    let mut site = FakeSite::new(vec![
        ("example.com", "/favicon.ico", Ok(Some(white.clone()))),
        ("example.com", "/", Ok(Some(page.clone()))),
        ("example.com", "/brand.png", Ok(Some(white.clone()))),
        ("www.example.com", "/favicon.ico", Ok(Some(white.clone()))),
    ]);
    assert_eq!(site.look_up(NAME_TIME), (Kind::None, Vec::new()));
    assert_eq!(site.asked.len(), 7, "{:?}", site.asked);
}

/// Each name has its own time; a lookup that ran out of it on a name, or that no name answered,
/// failed (tried again in 10 minutes), rather than found none.
#[test]
fn a_site_lookup_out_of_time_failed_rather_than_found_none() {
    // No time at all: nothing asked, failed.
    let mut site = FakeSite::new(Vec::new());
    assert_eq!(site.look_up(Duration::ZERO).0, Kind::Failed);
    assert!(site.asked.is_empty());
    // Every candidate answered without a picture: none.
    let mut site = FakeSite::new(Vec::new());
    assert_eq!(site.look_up(NAME_TIME).0, Kind::None);
    assert_eq!(site.asked.len(), 6, "two icons and the home page, on each name");
    // The site doesn't answer, its `www.` name has nothing: none, as before.
    let mut site = FakeSite::new(vec![
        ("example.com", "/apple-touch-icon.png", Err(())),
        ("example.com", "/favicon.ico", Err(())),
        ("example.com", "/", Err(())),
    ]);
    assert_eq!(site.look_up(NAME_TIME).0, Kind::None);
    // Neither answers: failed.
    type Answer = (&'static str, &'static str, Result<Option<Vec<u8>>, ()>);
    let down = |host: &'static str| -> [Answer; 3] { [(host, "/apple-touch-icon.png", Err(())), (host, "/favicon.ico", Err(())), (host, "/", Err(()))] };
    let mut site = FakeSite::new(down("example.com").into_iter().chain(down("www.example.com")).collect());
    assert_eq!(site.look_up(NAME_TIME).0, Kind::Failed);
}

#[test]
fn a_home_page_declares_its_icons_on_its_own_site_first() {
    use super::site::{Declared, MAX_ELSEWHERE, declared_icons, place_of};
    let at = |host: &str, path: &str| Declared { host: host.to_owned(), path: path.to_owned(), elsewhere: false };
    let cdn_at = |host: &str, path: &str| Declared { host: host.to_owned(), path: path.to_owned(), elsewhere: true };
    // As a maker's page: a path on the name asked.
    let maker = br#"<html><head><LINK REL="stylesheet" href="/a.css"><link rel="icon" type="image/x-icon" href="/favicon" /></head>"#;
    assert_eq!(declared_icons(maker, "maker.example", "www.maker.example"), [at("www.maker.example", "/favicon")]);
    // As a store's or a site builder's: every icon on another domain (a CDN), marked so, best
    // first (Apple's touch icon), at most two; after those on the site.
    let cdn = br#"<link href="https://cdn.shopstatic.example/webapp/favicon_48x48.png" rel="icon"/><link rel='apple-touch-icon' href='https://static.builder.example/media/x.jpg'>
        <link rel="icon" href="//third.cdn.example/f.ico"><link rel="icon" href="/own.ico">"#;
    assert_eq!(
        declared_icons(cdn, "shop.example", "www.shop.example"),
        [at("www.shop.example", "/own.ico"), cdn_at("static.builder.example", "/media/x.jpg"), cdn_at("cdn.shopstatic.example", "/webapp/favicon_48x48.png")]
    );
    assert_eq!(MAX_ELSEWHERE, 2);
    // Best first: Apple's touch icon, then the largest, SVG last; masks never; no duplicate.
    let many = br#"<link rel="shortcut icon" href="/s.ico"><link rel="icon" sizes="16x16 32x32" href="/32.png">
        <link rel="mask-icon" href="/m.png"><link rel="icon" type="image/svg+xml" href="/v"><link rel="icon" href="/x.svg?v=1">
        <link rel=icon sizes=192x192 href=/192.png><link rel="apple-touch-icon-precomposed" href="//cdn.example.com/a.png">
        <link rel="apple-touch-icon" href="https://www.example.com/touch.png?v=2&amp;x=1"><link rel="icon" href="/32.png">"#;
    assert_eq!(
        declared_icons(many, "example.com", "example.com"),
        [at("cdn.example.com", "/a.png"), at("www.example.com", "/touch.png?v=2&x=1"), at("example.com", "/192.png")]
    );
    // SVG ones after the others, whatever their size; a compressed one never.
    let svg = br#"<link rel="icon" type="image/svg+xml" sizes="any" href="/v"><link rel="icon" href="/z.svgz"><link rel="icon" href="/f.ico">"#;
    assert_eq!(declared_icons(svg, "example.com", "example.com"), [at("example.com", "/f.ico"), at("example.com", "/v")]);
    // What is not a web address MailALM asks: plain http, another scheme, credentials, a port, an
    // IP address, spaces; on the site or elsewhere.
    for href in [
        "http://example.com/i.png",
        "http://cdn.example.net/i.png",
        "data:image/png;base64,AAAA",
        "javascript:x",
        "https://user@example.com/i.png",
        "https://user@cdn.example.net/i.png",
        "https://example.com:8443/i.png",
        "https://cdn.example.net:8443/i.png",
        "https://[::1]/i.png",
        "https://203.0.113.7/i.png",
        "//10.0.0.1/i.png",
        "https://localhost/i.png",
        "/a b.png",
        "",
    ] {
        assert_eq!(place_of(href, "example.com", "example.com"), None, "{href}");
    }
    // Another domain, or one that only looks like the site: elsewhere.
    assert_eq!(place_of("https://cdn.example.net/x.ico", "example.com", "example.com"), Some(cdn_at("cdn.example.net", "/x.ico")));
    assert_eq!(place_of("//CDN.example.net/x.ico?v=3", "example.com", "www.example.com"), Some(cdn_at("cdn.example.net", "/x.ico?v=3")), "without its scheme");
    assert_eq!(place_of("https://notexample.com/i.png", "example.com", "example.com"), Some(cdn_at("notexample.com", "/i.png")));
    assert_eq!(place_of("https://example.com.evil.net/i.png", "example.com", "example.com"), Some(cdn_at("example.com.evil.net", "/i.png")));
    // On the site: a path, relative or not, or an address on it or a name under it.
    assert_eq!(place_of("favicon.png", "example.com", "www.example.com"), Some(at("www.example.com", "/favicon.png")), "relative to /");
    assert_eq!(place_of("/x.ico", "example.com", "www.example.com"), Some(at("www.example.com", "/x.ico")));
    assert_eq!(place_of("//static.example.com/x.ico", "example.com", "example.com"), Some(at("static.example.com", "/x.ico")));
    assert_eq!(place_of("https://WWW.Example.com.?x=1", "example.com", "example.com"), Some(at("www.example.com", "/?x=1")));
    // A character outside ASCII is percent-encoded, as a browser sends it.
    assert_eq!(place_of("/icône.png", "example.com", "example.com"), Some(at("example.com", "/ic%C3%B4ne.png")));
    // `<linkx>` is another element; a page cut in a tag is read up to there.
    assert!(declared_icons(br#"<linkx rel="icon" href="/a.png"><link rel="icon" href="/b"#, "example.com", "example.com").len() <= 1);
}

/// The people search: the internet's pictures only for an organization whose mail passed DMARC,
/// and only read from the disk (kept from a sender's lookup): nothing is asked of the internet
/// while the user types.
#[test]
fn the_people_search_shows_known_pictures_only() {
    let folder = scratch("people");
    let mut s = Senders::new(folder.clone(), SenderPictures::all_on());
    // A domain that never passed: nothing from the internet, no contact: nothing asked.
    s.want_person("ann@unknown.example");
    assert!(s.jobs.is_empty());
    assert!(s.person_picture("ann@unknown.example").is_none());
    // A domain that passed: Gravatar, the logo and the site's icon, each from the disk only.
    s.passes.record("example.com", crate::time::now());
    s.want_person("Jo@Example.com");
    assert_eq!(s.jobs.len(), 3);
    assert!(s.jobs.iter().all(|j| matches!(j, Job::Kept { .. })), "no lookup on the internet");
    assert!(matches!(&s.jobs[0], Job::Kept { key: Key::Gravatar(a), .. } if a == "jo@example.com"));
    assert!(matches!(&s.jobs[1], Job::Kept { key: Key::Domain(d), path, .. } if d == "example.com" && *path == cache::logo_path(&folder, "example.com")));
    assert_eq!(s.jobs[2].key(), &Key::Site("example.com".to_owned(), true));
    assert!(s.person_picture("jo@example.com").is_none(), "not read yet: passed over");
    // Asked again while under way: nothing more.
    s.want_person("jo@example.com");
    assert_eq!(s.jobs.len(), 3);
    // Gravatar had nothing kept for this address: looked up at once if this person writes.
    let (key, got) = run(s.jobs.pop_front().expect("the Gravatar job"), 1_800_000_000, &s.gate, s.epoch);
    assert_eq!(key, Key::Gravatar("jo@example.com".to_owned()));
    assert!(matches!(got, Got::Nothing(1_800_000_000)));
    // Off: nothing.
    s.set_choice(SenderPictures { on: false, ..SenderPictures::all_on() });
    s.want_person("jo@example.com");
    assert!(s.person_picture("jo@example.com").is_none());
    let _ = std::fs::remove_dir_all(&folder);
}

/// A picture not drawn for a while is let go (its texture freed); one drawn, or being looked up,
/// stays. Drawing a sender marks the slots read for it.
#[test]
fn pictures_not_drawn_for_a_while_are_let_go() {
    let dir = scratch("let-go");
    let mut s = Senders::new(dir.clone(), SenderPictures::all_on());
    let now = crate::time::now();
    let slot = |shown: i64, busy: bool| Slot { done: !busy, busy, again_at: i64::MAX, shown: AtomicI64::new(shown), ..Slot::default() };
    let old = Key::Gravatar("old@example.com".to_owned());
    let recent = Key::Gravatar("recent@example.com".to_owned());
    let busy = Key::Gravatar("busy@example.com".to_owned());
    let drawn = Key::Gravatar("zoe@example.com".to_owned());
    s.slots.insert(old.clone(), slot(now - FORGET_AFTER, false));
    s.slots.insert(recent.clone(), slot(now - FORGET_AFTER + 60, false));
    s.slots.insert(busy.clone(), slot(0, true));
    s.slots.insert(drawn.clone(), slot(0, false));
    // Zoe's sender is drawn: her Gravatar slot (found to have none) is read, so marked.
    assert_eq!(s.picture("zoe@example.com", None, Dmarc::Passed, false), None);
    s.forget_unseen(now);
    assert!(!s.slots.contains_key(&old), "not drawn for FORGET_AFTER: let go");
    assert!(s.slots.contains_key(&recent));
    assert!(s.slots.contains_key(&busy), "a lookup under way keeps its slot");
    assert!(s.slots.contains_key(&drawn), "drawn just now");
    // Let go, it is looked up again when it is wanted (from the disk first).
    s.want("old@example.com", None, Dmarc::Passed, false);
    assert!(s.jobs.iter().any(|j| j.key() == &old));
    let _ = std::fs::remove_dir_all(&dir);
}
