//! The durability profiles take effect on the store's connection.

mod common;

use common::Scratch;
use getriebe_store::{Profile, SqliteStore};

fn effective(store: &SqliteStore) -> Vec<(&'static str, String)> {
    store
        .effective_pragmas()
        .unwrap()
        .into_iter()
        .map(|(name, value)| (name, value.unwrap()))
        .collect()
}

// STORE-006: the store opens only if every pragma of its profile reads back as the profile requires, so the effective
// settings are the profile's, also when a database created with one profile is opened with the other.
#[test]
fn the_effective_pragmas_are_the_profile() {
    let full = if cfg!(target_vendor = "apple") {
        "1"
    } else {
        "0"
    };
    let durable = vec![
        ("journal_mode", "wal".to_string()),
        ("synchronous", "2".to_string()),
        ("fullfsync", full.to_string()),
        ("checkpoint_fullfsync", full.to_string()),
        ("foreign_keys", "1".to_string()),
    ];
    let dev = vec![
        ("journal_mode", "wal".to_string()),
        ("synchronous", "1".to_string()),
        ("fullfsync", "0".to_string()),
        ("checkpoint_fullfsync", "0".to_string()),
        ("foreign_keys", "1".to_string()),
    ];
    let scratch = Scratch::new("profiles");
    for (profile, expected) in [
        (Profile::Durable, &durable),
        (Profile::Dev, &dev),
        (Profile::Durable, &durable),
    ] {
        let store = SqliteStore::open(&scratch.db(), profile).unwrap();
        assert_eq!(store.profile(), profile);
        assert_eq!(&effective(&store), expected, "{}", profile.name());
    }
    assert_eq!(Profile::default(), Profile::Durable);
}
