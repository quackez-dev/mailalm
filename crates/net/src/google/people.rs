//! The People API (v1), read only: the user's contacts, to complete addresses (PLAN.md, K1), and
//! the address of each one's own photo, for the sender pictures; the user's "Other contacts"
//! (people they wrote to) and their organization's directory (Google Workspace), for the same
//! two uses, never shown as the user's contacts.

use mailalm_model::pim::Contact;

use super::{Api, GoogleClient, convert};
use crate::{NetError, Result};

/// Most contacts taken.
const MAX_CONTACTS: usize = 50_000;
/// Most "Other contacts", and most people of the directory, taken.
const MAX_OTHER_CONTACTS: usize = 20_000;
const MAX_DIRECTORY: usize = 20_000;
/// What is asked of each contact.
const PERSON_FIELDS: &str = "names,emailAddresses,phoneNumbers,organizations,photos";
/// What is asked of each other contact and each person of the directory: what completing an
/// address and a sender's picture need, nothing more.
const NAME_ADDRESS_PHOTO: &str = "names,emailAddresses,photos";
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

    /// The user's "Other contacts" (`otherContacts`, permission `contacts.other.readonly`): the
    /// people Google keeps because the user wrote to them, with their names, addresses and
    /// photos, the photo of their Google profile too (`sources` CONTACT and PROFILE, as the API
    /// takes them together), page by page, at most [`MAX_OTHER_CONTACTS`]. One without an
    /// address is left out.
    pub fn other_contacts(&mut self) -> Result<Vec<Contact>> {
        let first = format!(
            "{}/otherContacts?readMask={NAME_ADDRESS_PHOTO}&pageSize=1000&sources=READ_SOURCE_TYPE_CONTACT&sources=READ_SOURCE_TYPE_PROFILE",
            self.base(Api::People)
        );
        let items = self.pages(Api::People, &first, "otherContacts", MAX_OTHER_CONTACTS)?;
        Ok(items.iter().filter_map(convert::other_contact_of).collect())
    }

    /// The people of the user's organization's directory (`people:listDirectoryPeople`,
    /// permission `directory.readonly`, Google Workspace accounts: the domain's profiles,
    /// `DIRECTORY_SOURCE_TYPE_DOMAIN_PROFILE`), with their names, addresses and photos, page by
    /// page, at most [`MAX_DIRECTORY`]. One without an address is left out. A personal account
    /// has no directory: Google answers with an empty one, or refuses.
    pub fn directory(&mut self) -> Result<Vec<Contact>> {
        let first = format!(
            "{}/people:listDirectoryPeople?readMask={NAME_ADDRESS_PHOTO}&sources=DIRECTORY_SOURCE_TYPE_DOMAIN_PROFILE&pageSize=1000",
            self.base(Api::People)
        );
        let items = self.pages(Api::People, &first, "people", MAX_DIRECTORY)?;
        Ok(items.iter().filter_map(convert::directory_person_of).collect())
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
