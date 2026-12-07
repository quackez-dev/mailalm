//! The People API (v1), read only: the user's contacts, to complete addresses (PLAN.md, K1), and
//! the address of each one's own photo, for the sender pictures.

use mailalm_model::pim::Contact;

use super::{Api, GoogleClient, convert};
use crate::{NetError, Result};

/// Most contacts taken.
const MAX_CONTACTS: usize = 50_000;
/// What is asked of each contact.
const PERSON_FIELDS: &str = "names,emailAddresses,phoneNumbers,organizations,photos";
/// The largest contact photo taken.
const MAX_CONTACT_PHOTO: usize = 4 << 20;

impl GoogleClient {
    /// The user's contacts (`people/me/connections`), page by page, at most [`MAX_CONTACTS`];
    /// one without a name or an address is left out.
    pub fn contacts(&mut self) -> Result<Vec<Contact>> {
        let first = format!("{}/people/me/connections?personFields={PERSON_FIELDS}&pageSize=1000", self.base(Api::People));
        let items = self.pages(Api::People, &first, "connections", MAX_CONTACTS)?;
        Ok(items.iter().filter_map(convert::contact_of).collect())
    }
}

/// A Google contact's photo ([`Contact::photo_url`], as the People API gave it), for the sender
/// pictures: its bytes, at most 4 MB (checked and decoded by the caller). Only an `https://`
/// address on Google's picture servers (`googleusercontent.com`) is fetched; it goes with no
/// token (such an address is its own key, and the account's token never goes to another host),
/// no cookie and no `Referer`, as [`crate::fetch_picture`] fetches.
pub fn contact_photo(url: &str) -> Result<Vec<u8>> {
    if !convert::photo_url_ok(url) {
        return Err(NetError::Invalid("not the address of a Google contact's photo".into()));
    }
    crate::fetch_picture(url, MAX_CONTACT_PHOTO)
}
