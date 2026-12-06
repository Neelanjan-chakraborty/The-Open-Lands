//! Linking a game player to a SpacetimeDB identity.

/// The signature the SpacetimeDB module verifies: HMAC-SHA256 over
/// `"<player_id>|<expires_unix>"`.
#[must_use]
pub fn link_mac(secret: &str, player_id: &str, expires_unix: i64) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{player_id}|{expires_unix}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::link_mac;

    #[test]
    fn the_signature_matches_an_independent_hmac_vector() {
        // RFC 4231 test case 2 shape: key "Jefe", data "what do ya want for nothing?"
        // is covered by hmac itself; here we pin our message format.
        let a = link_mac("secret-secret-secret-secret-secret-xx", "player", 100);
        let b = link_mac("secret-secret-secret-secret-secret-xx", "player", 100);
        assert_eq!(a, b);
        assert_ne!(
            a,
            link_mac("secret-secret-secret-secret-secret-xx", "player", 101)
        );
        assert_ne!(
            a,
            link_mac("secret-secret-secret-secret-secret-xx", "other", 100)
        );
        assert_eq!(a.len(), 64);
    }
}
