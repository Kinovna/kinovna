//! Home screen as server-driven UI. Built-in rows are plain `HomeBlockProvider`s and are
//! merged with blocks from extensions;
//! clients have no row hardcoded and skip an unknown block type.

use std::collections::HashSet;
use std::sync::Arc;

use kinovna_db::items::{self, ListFilter};
use kinovna_db::playback as db_playback;
use kinovna_domain::permissions::plugin_use;
use kinovna_extensions::lists::ListKind;
use kinovna_extensions::types::UserCtx;
use kinovna_extensions::ui::{BlockItem, HomeBlockProvider, RowStyle, UiBlock, UiBlockBody};
use kinovna_extensions::{ExtError, ExtResult, async_trait, collect_home_blocks};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::watch;
use crate::state::AppState;

/// Number of cards in one row.
const ROW_LIMIT: usize = 20;
/// "Next episode" shows all started series (a reasonable cap).
const NEXT_UP_LIMIT: u32 = 200;

pub const CONTINUE: &str = "core.continue";
pub const NEXT_UP: &str = "core.next_up";
pub const LATEST_MOVIES: &str = "core.latest_movies";
pub const LATEST_SERIES: &str = "core.latest_series";
pub const WATCHLIST: &str = "core.watchlist";
pub const FAVORITES: &str = "core.favorites";

/// Names of built-in rows in the user's language (server-driven UI sends the finished text).
fn title(block: &str, lang: &str) -> &'static str {
    match (block, lang) {
        (CONTINUE, "cs") => "Pokračovat ve sledování",
        (CONTINUE, "sk") => "Pokračovať v sledovaní",
        (CONTINUE, _) => "Continue watching",
        (NEXT_UP, "cs") => "Další epizoda",
        (NEXT_UP, "sk") => "Ďalšia epizóda",
        (NEXT_UP, _) => "Next up",
        (LATEST_MOVIES, "cs") => "Nově přidané filmy",
        (LATEST_MOVIES, "sk") => "Novo pridané filmy",
        (LATEST_MOVIES, _) => "Recently added movies",
        (LATEST_SERIES, "cs") => "Nově přidané seriály",
        (LATEST_SERIES, "sk") => "Novo pridané seriály",
        (LATEST_SERIES, _) => "Recently added series",
        (WATCHLIST, "cs") => "Chci vidět",
        (WATCHLIST, "sk") => "Chcem vidieť",
        (WATCHLIST, _) => "Watchlist",
        (FAVORITES, "cs") => "Oblíbené",
        (FAVORITES, "sk") => "Obľúbené",
        (FAVORITES, _) => "Favorites",
        _ => "",
    }
}

fn row(
    id: &str,
    lang: &str,
    style: RowStyle,
    items: Vec<BlockItem>,
    link: Option<String>,
) -> Vec<UiBlock> {
    if items.is_empty() {
        return Vec::new();
    }
    vec![UiBlock {
        id: id.to_owned(),
        body: UiBlockBody::Row {
            title: title(id, lang).to_owned(),
            style,
            items,
            link,
        },
    }]
}

fn lang(ctx: &UserCtx) -> String {
    ctx.lang
        .as_ref()
        .map(|l| l.as_str().to_owned())
        .unwrap_or_else(|| "en".into())
}

fn ext(err: impl std::fmt::Display) -> ExtError {
    ExtError::Other(err.to_string())
}

fn plain(ids: impl IntoIterator<Item = Uuid>) -> Vec<BlockItem> {
    ids.into_iter()
        .map(|item_id| BlockItem {
            item_id,
            progress: None,
            badge: None,
        })
        .collect()
}

struct ContinueWatching(AppState);

#[async_trait]
impl HomeBlockProvider for ContinueWatching {
    fn id(&self) -> &str {
        CONTINUE
    }
    fn order(&self) -> i32 {
        10
    }
    async fn blocks(&self, ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        let rule = watch::resume_rule(&self.0);
        let rows = db_playback::in_progress(
            self.0.db(),
            ctx.user_id,
            ROW_LIMIT as u32,
            rule.min_ratio,
            rule.min_ms,
        )
        .await
        .map_err(ext)?;
        let items = rows
            .iter()
            .map(|s| BlockItem {
                item_id: s.media_item_id,
                progress: s
                    .duration_ms
                    .filter(|d| *d > 0)
                    .map(|d| (s.position_ms as f32 / d as f32).clamp(0.0, 1.0)),
                badge: None,
            })
            .collect();
        Ok(row(CONTINUE, &lang(ctx), RowStyle::Landscape, items, None))
    }
}

struct NextUp(AppState);

#[async_trait]
impl HomeBlockProvider for NextUp {
    fn id(&self) -> &str {
        NEXT_UP
    }
    fn order(&self) -> i32 {
        20
    }
    async fn blocks(&self, ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        // all started series: imported watches have the same time and a cut at
        // ROW_LIMIT would hide some of them
        let ids = watch::next_up_items(&self.0, ctx.user_id, NEXT_UP_LIMIT)
            .await
            .map_err(ext)?;
        Ok(row(
            NEXT_UP,
            &lang(ctx),
            RowStyle::Landscape,
            plain(ids),
            None,
        ))
    }
}

struct Latest {
    state: AppState,
    id: &'static str,
    kind: &'static str,
    order: i32,
}

#[async_trait]
impl HomeBlockProvider for Latest {
    fn id(&self) -> &str {
        self.id
    }
    fn order(&self) -> i32 {
        self.order
    }
    async fn blocks(&self, ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        let filter = ListFilter {
            kind: Some(self.kind.into()),
            sort: Some("added".into()),
            limit: ROW_LIMIT as u32,
            ..Default::default()
        };
        let rows = items::list(self.state.db(), &filter).await.map_err(ext)?;
        Ok(row(
            self.id,
            &lang(ctx),
            RowStyle::Poster,
            plain(rows.into_iter().map(|r| r.id)),
            // library sorted by most recently added, with pagination
            Some(format!("/library?kind={}&sort=added", self.kind)),
        ))
    }
}

/// The user's favorites or "want to watch" in list order.
struct SystemList {
    state: AppState,
    id: &'static str,
    kind: ListKind,
    order: i32,
}

#[async_trait]
impl HomeBlockProvider for SystemList {
    fn id(&self) -> &str {
        self.id
    }
    fn order(&self) -> i32 {
        self.order
    }
    async fn blocks(&self, ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        let Some(list) =
            kinovna_db::lists::system(self.state.db(), ctx.user_id, self.kind.as_str())
                .await
                .map_err(ext)?
        else {
            return Ok(Vec::new());
        };
        // list order (new items are at the beginning, the user can reorder it),
        // same as in "Show all"
        let items = kinovna_db::lists::items(self.state.db(), list.id)
            .await
            .map_err(ext)?;
        let ids = items.into_iter().take(ROW_LIMIT).map(|(id, _)| id);
        let link = Some(format!("/lists/{}", list.id));
        Ok(row(self.id, &lang(ctx), RowStyle::Poster, plain(ids), link))
    }
}

/// Built-in rows (order 10–40; extensions slot in between according to their `order`).
fn core_providers(state: &AppState) -> Vec<Arc<dyn HomeBlockProvider>> {
    vec![
        Arc::new(ContinueWatching(state.clone())),
        Arc::new(NextUp(state.clone())),
        Arc::new(SystemList {
            state: state.clone(),
            id: WATCHLIST,
            kind: ListKind::Watchlist,
            order: 25,
        }),
        Arc::new(SystemList {
            state: state.clone(),
            id: FAVORITES,
            kind: ListKind::Favorites,
            order: 45,
        }),
        Arc::new(Latest {
            state: state.clone(),
            id: LATEST_MOVIES,
            kind: "movie",
            order: 30,
        }),
        Arc::new(Latest {
            state: state.clone(),
            id: LATEST_SERIES,
            kind: "series",
            order: 40,
        }),
    ]
}

/// Home screen blocks: built-in and from extensions. An error in one provider omits only its blocks.
pub async fn blocks(state: &AppState, ctx: &UserCtx) -> Vec<UiBlock> {
    let mut providers = core_providers(state);
    providers.extend(
        state
            .extensions()
            .home_block_providers_where(|plugin| ctx.can(&plugin_use(plugin))),
    );
    collect_home_blocks(&providers, ctx).await
}

/// User setting key with a custom home page layout.
const LAYOUT_KEY: &str = "home.layout";
/// Maximum number of IDs in the layout (protection against an absurdly large save).
const LAYOUT_MAX_IDS: usize = 200;

/// A user's custom home page layout: the order of blocks and hidden blocks (by `id`).
/// Blocks that are not in the order (e.g. from a newly installed plugin) go after them in the
/// default order.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
pub struct HomeLayout {
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub hidden: Vec<String>,
}

impl HomeLayout {
    pub fn validate(&self) -> AppResult<()> {
        let ids = self.order.iter().chain(&self.hidden);
        if self.order.len() > LAYOUT_MAX_IDS
            || self.hidden.len() > LAYOUT_MAX_IDS
            || ids.clone().any(|id| id.is_empty() || id.len() > 128)
        {
            return Err(AppError::field("order", "invalid block ids"));
        }
        Ok(())
    }
}

pub async fn layout(state: &AppState, user_id: Uuid) -> AppResult<HomeLayout> {
    Ok(
        kinovna_db::user_settings::get(state.db(), user_id, LAYOUT_KEY)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
    )
}

pub async fn save_layout(state: &AppState, user_id: Uuid, layout: &HomeLayout) -> AppResult<()> {
    layout.validate()?;
    if layout == &HomeLayout::default() {
        kinovna_db::user_settings::delete(state.db(), user_id, LAYOUT_KEY).await?;
        return Ok(());
    }
    let value = serde_json::to_value(layout).expect("layout serializes");
    kinovna_db::user_settings::upsert(
        state.db(),
        user_id,
        LAYOUT_KEY,
        &value,
        time::OffsetDateTime::now_utc(),
    )
    .await?;
    Ok(())
}

/// Sorts blocks by the user's layout (keeps hidden ones, the caller decides).
pub fn arrange(mut blocks: Vec<UiBlock>, layout: &HomeLayout) -> Vec<UiBlock> {
    let position = |id: &str| layout.order.iter().position(|o| o == id);
    // stable sort: blocks from the layout by it, others after them in the default order
    blocks.sort_by_key(|b| position(&b.id).unwrap_or(usize::MAX));
    blocks
}

pub fn is_hidden(layout: &HomeLayout, id: &str) -> bool {
    layout.hidden.iter().any(|h| h == id)
}

/// Block name for the layout setting (blocks without a heading = notices, a banner without a title).
pub fn block_title(block: &UiBlock) -> Option<String> {
    match &block.body {
        UiBlockBody::Row { title, .. }
        | UiBlockBody::Grid { title, .. }
        | UiBlockBody::Countdown { title, .. } => Some(title.clone()),
        UiBlockBody::Banner { title, .. }
        | UiBlockBody::Feature { title, .. }
        | UiBlockBody::Notice { title, .. } => title.clone(),
    }
}

/// Skips links to items that do not exist (e.g. deleted or from a foreign extension);
/// a row without cards and a banner without an item disappear entirely.
///
/// Clients key rendering by the block `id` and the card `item_id`, so repeated
/// blocks (same `id`, the first one wins) and repeated cards in one block are omitted too.
pub fn retain_known(blocks: Vec<UiBlock>, known: &HashSet<Uuid>) -> Vec<UiBlock> {
    let mut block_ids = HashSet::new();
    blocks
        .into_iter()
        .filter_map(|mut block| {
            if !block_ids.insert(block.id.clone()) {
                return None;
            }
            match &mut block.body {
                UiBlockBody::Row { items, .. } | UiBlockBody::Grid { items, .. } => {
                    let mut seen = HashSet::new();
                    items.retain(|i| known.contains(&i.item_id) && seen.insert(i.item_id));
                    if items.is_empty() {
                        return None;
                    }
                }
                UiBlockBody::Banner { item_id, .. } | UiBlockBody::Feature { item_id, .. }
                    if !known.contains(item_id) =>
                {
                    return None;
                }
                // a countdown without a title stays, with a title the user cannot see, it disappears
                UiBlockBody::Countdown {
                    item_id: Some(item_id),
                    ..
                } if !known.contains(item_id) => return None,
                _ => {}
            }
            Some(block)
        })
        .collect()
}

/// IDs of items the blocks link to (for summaries in the response).
pub fn referenced_items(blocks: &[UiBlock]) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for block in blocks {
        match &block.body {
            UiBlockBody::Row { items, .. } | UiBlockBody::Grid { items, .. } => {
                ids.extend(items.iter().map(|i| i.item_id))
            }
            UiBlockBody::Banner { item_id, .. } | UiBlockBody::Feature { item_id, .. } => {
                ids.push(*item_id)
            }
            UiBlockBody::Countdown { item_id, .. } => ids.extend(*item_id),
            UiBlockBody::Notice { .. } => {}
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, items: &[Uuid]) -> UiBlock {
        UiBlock {
            id: id.into(),
            body: UiBlockBody::Row {
                title: id.into(),
                style: RowStyle::Poster,
                items: items
                    .iter()
                    .map(|&item_id| BlockItem {
                        item_id,
                        progress: None,
                        badge: None,
                    })
                    .collect(),
                link: None,
            },
        }
    }

    fn item_ids(block: &UiBlock) -> Vec<Uuid> {
        match &block.body {
            UiBlockBody::Row { items, .. } => items.iter().map(|i| i.item_id).collect(),
            _ => panic!("expected a row"),
        }
    }

    #[test]
    fn retain_known_drops_unknown_and_duplicates() {
        let (a, b, unknown) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let known = HashSet::from([a, b]);
        let blocks = vec![
            row("plugin.x.top", &[a, unknown, b, a]),
            row("plugin.x.top", &[b]),
            row("plugin.x.gone", &[unknown]),
        ];

        let kept = retain_known(blocks, &known);

        assert_eq!(kept.len(), 1, "duplicate id and empty row are dropped");
        assert_eq!(
            item_ids(&kept[0]),
            vec![a, b],
            "first occurrence wins, order kept"
        );
    }
}
