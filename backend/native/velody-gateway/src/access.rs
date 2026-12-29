//! Who may connect without the token, and the token: `velody_store::access` with the files of this gateway's configuration.

use std::io;
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use velody_logic::access::Network;
use velody_logic::secret::SecretString;
use velody_store::access::{self, Wrong};

use crate::config::Config;

/// Read at the start who is trusted.
///
/// # Errors
///
/// When the file or a line of it cannot be read, or others can write the file.
pub fn load(config: &Config) -> Result<Vec<Network>, Wrong> {
    access::trusted_nets(&config.nets_file, config.trusted_nets.as_deref())
}

/// The token of the gateway; one is made when there is none, `secrets.token_urlsafe(24)`.
///
/// # Errors
///
/// When the file cannot be read or made.
pub fn token(file: &Path) -> Result<SecretString, Wrong> {
    access::load_token(file, || {
        let mut bytes = [0; 24];
        getrandom::fill(&mut bytes).map_err(|why| io::Error::other(format!("no random bytes: {why}")))?;
        Ok(URL_SAFE_NO_PAD.encode(bytes).into())
    })
}
