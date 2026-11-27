use crate::config::{DEFAULT_Q_MODEL, DEFAULT_SUDACHI_DICT, DEFAULT_ZENZ_MODEL};
use crate::download::assets::{AssetId, APP_ASSETS};

#[test]
fn the_save_names_are_the_app_defaults() {
    let names: Vec<(AssetId, &str)> = APP_ASSETS
        .iter()
        .map(|asset| (asset.id, asset.file_name))
        .collect();
    assert_eq!(
        names,
        [
            (AssetId::Zenz, DEFAULT_ZENZ_MODEL),
            (AssetId::Proofread, DEFAULT_Q_MODEL),
            (AssetId::SudachiDict, DEFAULT_SUDACHI_DICT),
        ]
    );
}
