//! User language and item metadata in their language (fallback: sk → cs → en → default version).

use std::collections::HashMap;

use kinovna_db::items::ItemRow;
use kinovna_db::translations::{self, TranslationRow};
use kinovna_db::users;
use kinovna_domain::lang::{fallback_chain, is_supported};
use kinovna_domain::settings::keys;
use sqlx::types::Json;
use uuid::Uuid;

use crate::error::AppResult;
use crate::state::AppState;

/// Default server language (`general.ui_language`).
pub fn default_language(state: &AppState) -> String {
    let lang = state.settings().snapshot().str(keys::UI_LANGUAGE);
    if is_supported(&lang) {
        lang
    } else {
        "en".into()
    }
}

/// User language, or the server's default language.
pub async fn user_language(state: &AppState, user_id: Uuid) -> AppResult<String> {
    Ok(users::language(state.db(), user_id)
        .await?
        .filter(|l| is_supported(l))
        .unwrap_or_else(|| default_language(state)))
}

/// Overwrites the name, description and genres of items with text in the language `lang` (by the fallback chain).
/// Fields without a translation stay in the default version.
pub async fn localize(state: &AppState, rows: &mut [ItemRow], lang: &str) -> AppResult<()> {
    let chain = fallback_chain(lang);
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let mut by_item: HashMap<Uuid, Vec<TranslationRow>> = HashMap::new();
    for t in translations::for_items(state.db(), &ids, &chain).await? {
        by_item.entry(t.media_item_id).or_default().push(t);
    }
    for row in rows.iter_mut() {
        let Some(list) = by_item.get(&row.id) else {
            continue;
        };
        let ordered: Vec<&TranslationRow> = chain
            .iter()
            .filter_map(|l| list.iter().find(|t| t.language == *l))
            .collect();
        let text = |f: fn(&TranslationRow) -> Option<&String>| {
            ordered
                .iter()
                .find_map(|t| f(t).filter(|s| !s.trim().is_empty()).cloned())
        };
        if let Some(title) = text(|t| t.title.as_ref()) {
            row.title = title;
        }
        if let Some(overview) = text(|t| t.overview.as_ref()) {
            row.overview = Some(overview);
        }
        if let Some(genres) = ordered
            .iter()
            .find_map(|t| t.genres.as_ref().filter(|g| !g.0.is_empty()))
        {
            row.genres = Some(Json(genres.0.clone()));
        }
    }
    Ok(())
}
