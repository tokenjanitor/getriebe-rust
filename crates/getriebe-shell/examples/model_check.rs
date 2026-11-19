//! A model-check adapter for an embedding. The explorer is only a dev-dependency of this example.

mod support {
    pub mod soundness;
}

fn main() {
    let checker = support::soundness::Soundness::default();
    assert_eq!(checker.0, getriebe_check::Configuration::default());
}
