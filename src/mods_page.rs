//! The Mods page: the installed mods and the index's catalog, over
//! `mods::library`.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::changelog_markdown::markdown_document;
use crate::config::LauncherConfig;
use crate::diagnostics::{self, LogLevel};
use crate::game_install::inspect_install;
use crate::game_launch::RunningGame;
use crate::game_runtime::process_is_running;
use crate::mods::index::{Entry, Index};
use crate::mods::last_run::{self, LastRun};
use crate::mods::library::{InstalledMod, Library, Origin, Plan, needed_by, unneeded};
use crate::mods::readme;
use crate::mods::repository;
use crate::mods::resolve::offered;
use crate::mods::version::{Version, parse_tags, tag_number};
use crate::{
    AppWindow, MenuEntry, ModCardView, ModTagKind, ModTagView, NavBadgeKind, StatusKind,
    atomic_file, log_for_config, paths,
};

/// The `api` the launcher builds on: shown without a `uses` label or warning.
const OFFICIAL_API_SOURCE: &str = "https://github.com/Tutez64/DRH-Mod-API";

/// The tabs: Installed is 0.
const CATALOG: usize = 1;

/// The window's Mods page.
const MODS_PAGE: i32 = 3;

/// How a tab orders its list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sort {
    /// The order the game starts the mods in, which the user sets.
    LoadOrder,
    Name,
    /// The mods with an update first.
    Updates,
    /// The mods whose labels say the most is wrong first: see `problem_rank`.
    Problems,
    /// By when the offered version was published, the latest first.
    Updated,
    /// By when the first version was, the latest first.
    Added,
    /// By every version's downloads together.
    Downloads,
    /// By the offered version's downloads.
    VersionDownloads,
}

impl Sort {
    /// Its name in `config.json`.
    fn key(self) -> &'static str {
        match self {
            Self::LoadOrder => "load_order",
            Self::Name => "name",
            Self::Updates => "updates",
            Self::Problems => "problems",
            Self::Updated => "updated",
            Self::Added => "added",
            Self::Downloads => "downloads",
            Self::VersionDownloads => "version_downloads",
        }
    }
}

/// Each tab's sorts as the list names them, the one it starts with first.
const SORTS: [&[(Sort, &str)]; 2] = [
    &[
        (Sort::LoadOrder, "Load order"),
        (Sort::Name, "Name"),
        (Sort::Updates, "Updates first"),
        (Sort::Problems, "Problems first"),
    ],
    &[
        (Sort::Downloads, "Downloads: all versions"),
        (Sort::VersionDownloads, "Downloads: latest version"),
        (Sort::Added, "Newest"),
        (Sort::Updated, "Last updated"),
        (Sort::Name, "Name"),
    ],
];

/// Where `tab` lists the sort `config.json` names: its first one when that
/// is none of its own.
fn saved_sort(tab: usize, key: &str) -> usize {
    SORTS[tab]
        .iter()
        .position(|(sort, _)| sort.key() == key)
        .unwrap_or(0)
}

const MOD_GUIDE_URL: &str = "https://drhlauncher.com/docs/making-a-mod/";

/// The website has a page for each mod of the index, under its id.
const WEBSITE_MODS_URL: &str = "https://drhlauncher.com/mods/";

#[derive(Default)]
struct Page {
    index: Option<Index>,
    index_error: Option<String>,
    fetching: bool,
    fetched: bool,
    mods: Vec<InstalledMod>,
    enabled: Vec<String>,
    /// The ids the list shows, in order.
    rows: Vec<String>,
    // Each tab as it was left: its search, its sort in `SORTS`, whether a
    // mod's page is open, and where the list and the page were scrolled.
    selected: [Option<String>; 2],
    search: [String; 2],
    sort: [usize; 2],
    /// The Catalog leaves out the mods that are installed.
    hide_installed: bool,
    /// The Installed list leaves out the disabled mods.
    hide_disabled: bool,
    /// The mods disabled while it did: still listed until the list is left,
    /// for a row not to vanish under the click that disables it.
    kept: BTreeSet<String>,
    /// The mod the right-click menu is open on, and what its entries do.
    menu: Option<(String, Vec<MenuChoice>)>,
    detail_open: [bool; 2],
    list_scroll: [f32; 2],
    detail_scroll: [f32; 2],
    /// The last action's failure, until dismissed or an action succeeds.
    error: Option<String>,
    /// An action waiting for the user to confirm it.
    confirm: Option<Confirm>,
    /// The mod an operation is running on, and what it shows meanwhile.
    working: Option<(String, &'static str)>,
    /// The installed DRH tag's number.
    tag: Option<u32>,
    /// Every installed mod in the user's order, the disabled ones in their
    /// place.
    order: Vec<String>,
    game: Game,
    /// The game's report on the mods it started, read with the folder.
    last_run: Option<LastRun>,
    /// The latest release of each mod installed from its repository, read
    /// with the index.
    releases: BTreeMap<String, Entry>,
    /// The catalog's mods the user has had listed, kept in the install's
    /// data, once `seen_read`. None: the catalog was never listed.
    seen: Option<BTreeSet<String>>,
    seen_read: bool,
    /// Those that were new the last time the Catalog was opened on some:
    /// marked from then on, for the user to find them in the list, until
    /// newer ones take their place or the launcher closes.
    new: BTreeSet<String>,
    /// What the sidebar's badge had to show, by `signals`, as of the last
    /// time the page was open, kept in the install's data once `seen_read`.
    /// None: the page was never open since the badge exists.
    noticed: Option<BTreeSet<String>>,
    /// A fetch of the index for the badge alone is running.
    watching_index: bool,
    /// Counts the reads of a link or zip, so a cancelled one is dropped.
    elsewhere: u64,
    /// What the last one gave.
    elsewhere_found: Option<Result<Elsewhere, String>>,
}

/// The last game this launcher started with its mods folder.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Game {
    /// None this session: a report present is from an earlier one.
    #[default]
    None,
    Running,
    Exited,
}

type Shared = Arc<Mutex<Page>>;

/// What waits for the user to go past the notice on playing with mods.
type Deferred = Box<dyn FnOnce()>;

/// What the user asked for on a mod.
#[derive(Clone)]
enum Action {
    Install(Entry),
    Update(Entry),
    /// Every update the Installed list offers, in its order.
    UpdateAll(Vec<Entry>),
    Enable(String),
    Disable(String),
    Uninstall(String),
    InstallFrom(Elsewhere),
}

/// A mod not from the index.
#[derive(Clone)]
enum Elsewhere {
    /// Its repository's latest release.
    Release(Entry),
    /// Extracted from a zip, not installed yet.
    Zip(InstalledMod),
}

impl Elsewhere {
    fn id(&self) -> &str {
        match self {
            Elsewhere::Release(entry) => &entry.id,
            Elsewhere::Zip(staged) => &staged.id,
        }
    }

    fn name_and_version(&self) -> String {
        match self {
            Elsewhere::Release(entry) => format!("{} {}", entry.name, entry.version),
            Elsewhere::Zip(staged) => format!("{} {}", staged.name, staged.version),
        }
    }
}

struct Confirm {
    action: Action,
    title: String,
    text: String,
    button: String,
}

/// The page, for the game launch to tell it about a game.
pub(crate) struct ModsPage(Context);

impl ModsPage {
    /// Runs `then` once the user went past the notice on playing with mods,
    /// showing it first if they never did.
    pub(crate) fn disclose_then(&self, then: impl FnOnce() + 'static) {
        self.0.disclose_then(then);
    }

    /// A game was just started: with the launcher's mods folder, the page
    /// follows it until it exits, reading its report.
    pub(crate) fn game_launched(&self, with_mods: bool) {
        if !with_mods {
            return;
        }
        let context = &self.0;
        {
            let mut page = context.page.lock().expect("mods page lock poisoned");
            page.game = Game::Running;
            page.last_run = None;
        }
        let on = context.clone();
        context
            .game_poll
            .start(TimerMode::Repeated, GAME_POLL_INTERVAL, move || {
                on.follow_game()
            });
    }

    /// Keeps the sidebar's badge up to date while the page is not open:
    /// from what is installed and the index's copy at once, then with the
    /// index fetched now and every hour, and the installed DRH and the last
    /// game's report read every minute.
    pub(crate) fn watch(&self) {
        let context = &self.0;
        let view = context.view();
        if let Some(dir) = &view.install_dir {
            let mut page = view.lock();
            if page.index.is_none() {
                page.index = Index::cached(&paths::mod_index_cache_file(dir));
            }
        }
        view.rescan();
        view.render_badge();
        context.fetch_index_for_badge();
        let on = context.clone();
        context
            .local_watch
            .start(TimerMode::Repeated, LOCAL_WATCH_INTERVAL, move || {
                on.read_local_state_for_badge();
            });
        let on = context.clone();
        context
            .index_watch
            .start(TimerMode::Repeated, INDEX_WATCH_INTERVAL, move || {
                on.fetch_index_for_badge();
            });
    }
}

/// How often the page reads the report while the game runs.
const GAME_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How often the badge reads the installed DRH and the last game's report.
const LOCAL_WATCH_INTERVAL: Duration = Duration::from_secs(60);

/// How often the badge fetches the index, which changes about once a day:
/// unchanged, the answer is a few hundred bytes.
const INDEX_WATCH_INTERVAL: Duration = Duration::from_secs(60 * 60);

pub(crate) fn register(
    ui: &AppWindow,
    config: &Rc<RefCell<LauncherConfig>>,
    app_shutting_down: &Arc<AtomicBool>,
    game_process: &Rc<RefCell<Option<RunningGame>>>,
) -> ModsPage {
    let context = Context {
        ui: ui.as_weak(),
        config: Rc::clone(config),
        app_shutting_down: Arc::clone(app_shutting_down),
        page: Arc::default(),
        game_process: Rc::clone(game_process),
        game_poll: Rc::default(),
        local_watch: Rc::default(),
        index_watch: Rc::default(),
        after_disclosure: Rc::default(),
    };
    {
        let config = config.borrow();
        let saved = &config.mods_sort;
        let view = context.view();
        let mut page = view.lock();
        page.sort = [
            saved_sort(0, &saved.installed),
            saved_sort(CATALOG, &saved.catalog),
        ];
        page.hide_installed = config.mods_catalog_hide_installed;
        page.hide_disabled = config.mods_installed_hide_disabled;
    }

    let on = context.clone();
    ui.on_ensure_mods(move || {
        let view = on.view();
        view.lock().kept.clear();
        view.rescan();
        // Nothing installed yet: the Catalog is where to start.
        if view.lock().mods.is_empty()
            && let Some(ui) = view.ui.upgrade()
        {
            ui.set_mods_page(CATALOG as i32);
            ui.set_mod_detail_open(false);
        }
        let fetch = {
            let mut page = view.lock();
            if page.index.is_none() {
                page.index = view
                    .install_dir
                    .as_deref()
                    .and_then(|dir| Index::cached(&paths::mod_index_cache_file(dir)));
            }
            !page.fetched && !page.fetching
        };
        view.render();
        if fetch {
            on.fetch_index();
        }
    });

    let on = context.clone();
    ui.on_refresh_mods(move || {
        let view = on.view();
        view.rescan();
        view.render();
        on.fetch_index();
    });

    let on = context.clone();
    ui.on_select_mods_page(move |tab| {
        let view = on.view();
        let Some(ui) = view.ui.upgrade() else {
            return;
        };
        let (Ok(new), old) = (usize::try_from(tab), view.tab()) else {
            return;
        };
        {
            let mut page = view.lock();
            page.detail_open[old] = ui.get_mod_detail_open();
            page.list_scroll[old] = ui.get_mod_list_scroll();
            page.detail_scroll[old] = ui.get_mod_detail_scroll();
            page.kept.clear();
        }
        ui.set_mods_page(tab);
        let page = view.lock();
        ui.set_mod_search(page.search[new].clone().into());
        ui.set_mod_detail_open(page.detail_open[new]);
        ui.set_mod_list_scroll(page.list_scroll[new]);
        ui.set_mod_detail_scroll(page.detail_scroll[new]);
        drop(page);
        view.render();
    });

    let on = context.clone();
    ui.on_select_mod(move |row| {
        let view = on.view();
        if view.select_row(row) {
            if let Some(ui) = view.ui.upgrade() {
                ui.set_mod_detail_open(true);
                ui.set_mod_detail_scroll(0.0);
            }
            view.render();
        }
    });

    let on = context.clone();
    ui.on_fill_mod_menu(move |row| {
        let view = on.view();
        let Some(ui) = view.ui.upgrade() else {
            return;
        };
        let mut page = view.lock();
        let id = usize::try_from(row)
            .ok()
            .and_then(|row| page.rows.get(row).cloned());
        let entries = id
            .as_deref()
            .map(|id| menu(&actions(&page, id), ui.get_mods_busy()))
            .unwrap_or_default();
        let (does, shown): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        page.menu = id.map(|id| (id, does));
        ui.set_mod_menu_entries(ModelRc::new(VecModel::from(shown)));
    });

    let on = context.clone();
    ui.on_mod_menu_chosen(move |index| {
        let view = on.view();
        let (Some(ui), Some((id, does))) = (view.ui.upgrade(), view.lock().menu.take()) else {
            return;
        };
        let Some(chosen) = usize::try_from(index).ok().and_then(|at| does.get(at)) else {
            return;
        };
        // The mod the menu was opened on, even if the list changed since.
        let tab = view.tab();
        view.lock().selected[tab] = Some(id.clone());
        match chosen {
            MenuChoice::Open => {
                ui.set_mod_detail_open(true);
                ui.set_mod_detail_scroll(0.0);
                view.render();
            }
            MenuChoice::Primary => on.primary_action(),
            MenuChoice::Update => ui.invoke_mod_update(),
            MenuChoice::Uninstall => ui.invoke_mod_uninstall(),
            MenuChoice::CopyLink => {
                let link = website_page(&view.lock(), &id);
                ui.invoke_copy_link(link.unwrap_or_default().into());
            }
            MenuChoice::Repository => ui.invoke_open_mod_repository(),
            MenuChoice::Folder => ui.invoke_open_mod_folder(),
        }
    });

    let on = context.clone();
    ui.on_toggle_mod(move |row| {
        if on.view().select_row(row) {
            on.primary_action();
        }
    });

    let on = context.clone();
    ui.on_move_mod(move |row, delta| {
        let view = on.view();
        if view.select_row(row) {
            view.move_selected(delta);
        }
    });

    let on = context.clone();
    ui.on_mod_search_edited(move |text| {
        let view = on.view();
        let tab = view.tab();
        {
            let mut page = view.lock();
            // Switching tabs brings the tab's own search back, which lands
            // here too: the list is already the right one, where it was left.
            if page.search[tab] == text.as_str() {
                return;
            }
            page.search[tab] = text.to_string();
        }
        // Other results: show them from the first one.
        if let Some(ui) = view.ui.upgrade() {
            ui.set_mod_list_scroll(0.0);
        }
        view.render();
    });

    let on = context.clone();
    ui.on_mod_sort_selected(move |sort| {
        let view = on.view();
        let tab = view.tab();
        let sort = {
            let mut page = view.lock();
            let Some(sort) = usize::try_from(sort)
                .ok()
                .filter(|sort| *sort < SORTS[tab].len() && *sort != page.sort[tab])
            else {
                return;
            };
            page.sort[tab] = sort;
            SORTS[tab][sort].0
        };
        // Kept for the next time the launcher starts.
        {
            let mut config = on.config.borrow_mut();
            let saved = if tab == CATALOG {
                &mut config.mods_sort.catalog
            } else {
                &mut config.mods_sort.installed
            };
            *saved = sort.key().to_string();
            if let Err(error) = config.save() {
                log_for_config(&config, diagnostics::LogLevel::Error, &error.to_string());
            }
        }
        // Another order: show it from its first mod.
        if let Some(ui) = view.ui.upgrade() {
            ui.set_mod_list_scroll(0.0);
        }
        view.render();
    });

    let on = context.clone();
    ui.on_mods_hide_installed_toggled(move |hide| {
        let view = on.view();
        {
            let mut page = view.lock();
            if page.hide_installed == hide {
                return;
            }
            page.hide_installed = hide;
        }
        // Kept for the next time the launcher starts.
        {
            let mut config = on.config.borrow_mut();
            config.mods_catalog_hide_installed = hide;
            if let Err(error) = config.save() {
                log_for_config(&config, diagnostics::LogLevel::Error, &error.to_string());
            }
        }
        // Another list: show it from its first mod.
        if let Some(ui) = view.ui.upgrade() {
            ui.set_mod_list_scroll(0.0);
        }
        view.render();
    });

    let on = context.clone();
    ui.on_mods_hide_disabled_toggled(move |hide| {
        let view = on.view();
        {
            let mut page = view.lock();
            if page.hide_disabled == hide {
                return;
            }
            page.hide_disabled = hide;
            page.kept.clear();
        }
        // Kept for the next time the launcher starts.
        {
            let mut config = on.config.borrow_mut();
            config.mods_installed_hide_disabled = hide;
            if let Err(error) = config.save() {
                log_for_config(&config, diagnostics::LogLevel::Error, &error.to_string());
            }
        }
        // Another list: show it from its first mod.
        if let Some(ui) = view.ui.upgrade() {
            ui.set_mod_list_scroll(0.0);
        }
        view.render();
    });

    let on = context.clone();
    ui.on_mod_primary_action(move || on.primary_action());

    let on = context.clone();
    ui.on_mod_update(move || {
        if let Some(entry) = on.view().selected_update() {
            on.ask(Action::Update(entry));
        }
    });

    let on = context.clone();
    ui.on_mods_update_all(move || {
        let view = on.view();
        let updates = updates(&view.lock());
        if !updates.is_empty() {
            on.ask(Action::UpdateAll(updates));
        }
    });

    let on = context.clone();
    ui.on_mod_uninstall(move || {
        let view = on.view();
        let id = view.selected_id(&view.lock());
        if let Some(id) = id {
            on.ask(Action::Uninstall(id));
        }
    });

    let on = context.clone();
    ui.on_mod_confirm_accepted(move || {
        let view = on.view();
        let confirm = view.lock().confirm.take();
        view.render();
        if let Some(confirm) = confirm {
            on.run(confirm.action);
        }
    });

    let on = context.clone();
    ui.on_mod_confirm_cancelled(move || {
        let view = on.view();
        let confirm = view.lock().confirm.take();
        if let (Some(dir), Some(Action::InstallFrom(Elsewhere::Zip(_)))) =
            (&view.install_dir, confirm.map(|confirm| confirm.action))
        {
            Library::new(dir).discard_staged();
        }
        view.render();
    });

    let on = context.clone();
    ui.on_mod_install_from_link(move |link| {
        let Some(ui) = on.ui.upgrade() else {
            return;
        };
        let Some(source) = repository::from_link(&link) else {
            ui.set_mod_elsewhere_error(
                "That is not a GitHub repository's link, such as https://github.com/owner/DRH-Mod-Name."
                    .into(),
            );
            return;
        };
        on.read_elsewhere(
            format!("Reading the latest release of {source}..."),
            move |_| repository::latest_entry(&source).map(Elsewhere::Release),
        );
    });

    let on = context.clone();
    ui.on_mod_install_from_zip(move || {
        let Some(ui) = on.ui.upgrade() else {
            return;
        };
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a mod's zip")
            .add_filter("Zip", &["zip"])
            .set_parent(&ui.window().window_handle());
        let on = on.clone();
        let _ = slint::spawn_local(async move {
            if let Some(file) = dialog.pick_file().await {
                let zip = file.path().to_path_buf();
                on.read_elsewhere("Reading the zip...".to_string(), move |library| {
                    library.stage_zip(&zip).map(Elsewhere::Zip)
                });
            }
        });
    });

    let on = context.clone();
    ui.on_mod_elsewhere_cancelled(move || {
        on.view().lock().elsewhere += 1;
        if let Some(ui) = on.ui.upgrade() {
            ui.set_mod_elsewhere_visible(false);
        }
    });

    let on = context.clone();
    ui.on_mod_elsewhere_ready(move || {
        let view = on.view();
        let (Some(ui), Some(found)) = (view.ui.upgrade(), view.lock().elsewhere_found.take())
        else {
            return;
        };
        ui.set_mod_elsewhere_working("".into());
        match found {
            Ok(found) => {
                ui.set_mod_elsewhere_visible(false);
                on.ask(Action::InstallFrom(found));
            }
            Err(error) => {
                if let Some(dir) = &view.install_dir {
                    log(dir, LogLevel::Warn, &format!("Mods: {error}"));
                }
                ui.set_mod_elsewhere_error(error.into());
            }
        }
    });

    let on = context.clone();
    ui.on_open_mod_guide(move || {
        if let Some(ui) = on.ui.upgrade() {
            crate::open_external_link_from_ui(
                &ui,
                &on.config.borrow(),
                "Making a mod",
                MOD_GUIDE_URL,
            );
        }
    });

    let on = context.clone();
    ui.on_mods_disclosure_continue(move || {
        {
            let mut config = on.config.borrow_mut();
            config.mods_disclosure_confirmed = true;
            if let Err(error) = config.save() {
                log_for_config(&config, diagnostics::LogLevel::Error, &error.to_string());
            }
        }
        if let Some(ui) = on.ui.upgrade() {
            ui.set_mods_disclosure_visible(false);
        }
        let then = on.after_disclosure.borrow_mut().take();
        if let Some(then) = then {
            then();
        }
    });

    let on = context.clone();
    ui.on_mods_disclosure_close(move || {
        on.after_disclosure.borrow_mut().take();
        if let Some(ui) = on.ui.upgrade() {
            ui.set_mods_disclosure_visible(false);
        }
    });

    let on = context.clone();
    ui.on_dismiss_mods_error(move || {
        let view = on.view();
        view.lock().error = None;
        view.render();
    });

    let on = context.clone();
    ui.on_open_mod_folder(move || {
        let view = on.view();
        let folder = {
            let page = view.lock();
            view.selected_id(&page)
                .and_then(|id| page.mods.iter().find(|m| m.id == id))
                .map(|m| m.folder.clone())
        };
        if let Some(Err(error)) = folder.map(|folder| crate::open_folder(&folder)) {
            view.fail(error);
            view.render();
        }
    });

    let on = context.clone();
    ui.on_open_mod_repository(move || {
        let view = on.view();
        let url = {
            let page = view.lock();
            view.selected_id(&page)
                .and_then(|id| repository_of(&page, &id))
        };
        if let (Some(ui), Some(url)) = (view.ui.upgrade(), url) {
            crate::open_external_link_from_ui(&ui, &on.config.borrow(), "Mod repository", &url);
        }
    });

    let on = context.clone();
    ui.on_open_mods_folder(move || {
        let view = on.view();
        let Some(dir) = view.install_dir.clone() else {
            return;
        };
        let folder = paths::mods_dir(&dir);
        let result = std::fs::create_dir_all(&folder)
            .map_err(|error| format!("Could not create {}: {error}", folder.display()))
            .and_then(|()| crate::open_folder(&folder));
        if let Err(error) = result {
            view.fail(error);
            view.render();
        }
    });

    ModsPage(context)
}

/// What the callbacks hold, on the UI thread.
#[derive(Clone)]
struct Context {
    ui: slint::Weak<AppWindow>,
    config: Rc<RefCell<LauncherConfig>>,
    app_shutting_down: Arc<AtomicBool>,
    page: Shared,
    game_process: Rc<RefCell<Option<RunningGame>>>,
    /// Runs while a game started with the mods folder does.
    game_poll: Rc<Timer>,
    /// Reads again, for the sidebar's badge, what may change while the
    /// page is not open: the installed DRH and the last game's report.
    local_watch: Rc<Timer>,
    /// Fetches the index again for the badge.
    index_watch: Rc<Timer>,
    /// What the notice on playing with mods holds back until it is
    /// confirmed.
    after_disclosure: Rc<RefCell<Option<Deferred>>>,
}

impl Context {
    fn disclose_then(&self, then: impl FnOnce() + 'static) {
        if self.config.borrow().mods_disclosure_confirmed {
            then();
            return;
        }
        *self.after_disclosure.borrow_mut() = Some(Box::new(then));
        if let Some(ui) = self.ui.upgrade() {
            ui.set_mods_disclosure_asking(true);
            ui.set_mods_disclosure_visible(true);
        }
    }

    /// Reads the report again while the page is shown, and once the game
    /// has exited.
    fn follow_game(&self) {
        let view = self.view();
        let running = process_is_running(&self.game_process);
        if !running {
            view.lock().game = Game::Exited;
            self.game_poll.stop();
        }
        let shown = view
            .ui
            .upgrade()
            .is_some_and(|ui| ui.get_active_page() == MODS_PAGE);
        if !running || shown {
            view.read_last_run();
            view.render();
        }
    }

    /// What may change while the page is not open, for the badge. Not while
    /// an action runs on the mods, which reads them itself once done.
    fn read_local_state_for_badge(&self) {
        let view = self.view();
        let Some(dir) = view.install_dir.clone() else {
            return;
        };
        {
            let mut page = view.lock();
            if page.working.is_some() {
                return;
            }
            page.tag = installed_tag(&dir);
        }
        view.read_last_run();
        view.render_badge();
    }

    /// Fetches the index for the badge, without what only the page needs:
    /// the dependencies resolved again, and the latest release of each mod
    /// from its repository, which asks GitHub's API.
    fn fetch_index_for_badge(&self) {
        let view = self.view();
        let Some(dir) = view.install_dir.clone() else {
            return;
        };
        {
            let mut page = view.lock();
            if page.watching_index {
                return;
            }
            page.watching_index = true;
        }
        let config = self.config.borrow().clone();
        let app_shutting_down = Arc::clone(&self.app_shutting_down);
        thread::spawn(move || {
            let index = Index::fetch_and_cache(&paths::mod_index_cache_file(&dir));
            {
                let mut page = view.lock();
                page.watching_index = false;
                match index {
                    Ok(index) => page.index = Some(index),
                    // The page says so when it fetches the index itself.
                    Err(error) => log(&dir, LogLevel::Info, &error),
                }
            }
            crate::invoke_on_event_loop(&config, &app_shutting_down, move || {
                if view.is_open() {
                    view.render();
                } else {
                    view.render_badge();
                }
            });
        });
    }

    fn view(&self) -> View {
        View {
            ui: self.ui.clone(),
            page: Arc::clone(&self.page),
            install_dir: self.config.borrow().install_dir.clone(),
        }
    }

    fn fetch_index(&self) {
        let view = self.view();
        let Some(dir) = view.install_dir.clone() else {
            return;
        };
        {
            let mut page = view.lock();
            if page.fetching {
                return;
            }
            page.fetching = true;
        }
        view.render();
        let config = self.config.borrow().clone();
        let app_shutting_down = Arc::clone(&self.app_shutting_down);
        thread::spawn(move || {
            let index = Index::fetch_and_cache(&paths::mod_index_cache_file(&dir));
            if let Err(error) = &index {
                log(&dir, LogLevel::Warn, error);
            }
            // A DRH install, update or rollback since the last resolution:
            // the dependencies again, for the new tag.
            let tag = installed_tag(&dir);
            let library = Library::new(&dir);
            let refreshed = match &index {
                Ok(index) if library.needs_refresh(tag) => Some(library.refresh(index, tag)),
                _ => None,
            };
            if let Some(Ok(warnings)) = &refreshed {
                log(
                    &dir,
                    LogLevel::Info,
                    "Mods: resolved the dependencies again for the installed DRH.",
                );
                for warning in warnings {
                    log(&dir, LogLevel::Warn, &format!("Mods: {warning}"));
                }
            }
            let releases = latest_releases(&dir, &library);
            {
                let mut page = view.lock();
                page.releases = releases;
                page.fetching = false;
                page.fetched = true;
                match index {
                    Ok(index) => {
                        page.index = Some(index);
                        page.index_error = None;
                    }
                    Err(error) => page.index_error = Some(error),
                }
            }
            if let Some(Err(error)) = refreshed {
                view.fail(error);
            }
            crate::invoke_on_event_loop(&config, &app_shutting_down, move || {
                view.rescan();
                view.render();
            });
        });
    }

    /// Reads a mod from a link or a zip on a thread, `working` showing
    /// meanwhile; `mod-elsewhere-ready` takes it.
    fn read_elsewhere(
        &self,
        working: String,
        read: impl FnOnce(&Library) -> Result<Elsewhere, String> + Send + 'static,
    ) {
        let view = self.view();
        let (Some(dir), Some(ui)) = (view.install_dir.clone(), view.ui.upgrade()) else {
            return;
        };
        ui.set_mod_elsewhere_working(working.into());
        ui.set_mod_elsewhere_error("".into());
        let attempt = {
            let mut page = view.lock();
            page.elsewhere += 1;
            page.elsewhere
        };
        let config = self.config.borrow().clone();
        let app_shutting_down = Arc::clone(&self.app_shutting_down);
        thread::spawn(move || {
            let library = Library::new(&dir);
            let found = read(&library);
            {
                let mut page = view.lock();
                if page.elsewhere != attempt {
                    if let Ok(Elsewhere::Zip(_)) = found {
                        library.discard_staged();
                    }
                    return;
                }
                page.elsewhere_found = Some(found);
            }
            crate::invoke_on_event_loop(&config, &app_shutting_down, move || {
                if let Some(ui) = view.ui.upgrade() {
                    ui.invoke_mod_elsewhere_ready();
                }
            });
        });
    }

    /// Runs `action` once the user has seen what it would break, and has
    /// confirmed an uninstall or a mod from elsewhere.
    fn ask(&self, action: Action) {
        // Installing or enabling is playing with mods from then on.
        if matches!(
            action,
            Action::Install(_) | Action::Enable(_) | Action::InstallFrom(_)
        ) && !self.config.borrow().mods_disclosure_confirmed
        {
            let on = self.clone();
            self.disclose_then(move || on.ask(action));
            return;
        }
        let view = self.view();
        let Some(dir) = view.install_dir.clone() else {
            return;
        };
        let asked = {
            let page = view.lock();
            consequences(&page, &Library::new(&dir), &action)
                .map(|consequences| confirmation(&page, &action, &consequences))
        };
        match asked {
            Ok(None) => self.run(action),
            Ok(Some(confirm)) => {
                view.lock().confirm = Some(confirm);
                view.render();
            }
            Err(error) => {
                view.fail(error);
                view.render();
            }
        }
    }

    fn run(&self, action: Action) {
        let view = self.view();
        match action {
            Action::Install(entry) => self.in_background(
                (entry.id.clone(), "Installing..."),
                move |library, index, tag| {
                    let warnings = library.install(&index, &entry, tag)?;
                    Ok((
                        format!("Installed {} {}.", entry.name, entry.version),
                        warnings,
                    ))
                },
            ),
            Action::Update(entry) => self.in_background(
                (entry.id.clone(), "Updating..."),
                move |library, index, tag| {
                    let warnings = library.update(&index, &entry, tag)?;
                    Ok((
                        format!("Updated {} to {}.", entry.name, entry.version),
                        warnings,
                    ))
                },
            ),
            Action::UpdateAll(entries) => {
                let Some(first) = entries.first().map(|entry| entry.id.clone()) else {
                    return;
                };
                let shown = self.view();
                let config = self.config.borrow().clone();
                let app_shutting_down = Arc::clone(&self.app_shutting_down);
                self.in_background((first, "Updating..."), move |library, index, tag| {
                    let (mut updated, mut warnings, mut failed) =
                        (Vec::new(), Vec::new(), Vec::new());
                    for entry in entries {
                        // An earlier one may have brought it, as what it needs.
                        let installed = library
                            .scan()?
                            .into_iter()
                            .find(|m| m.id == entry.id)
                            .and_then(|m| Version::parse(&m.version));
                        if installed >= entry.parsed_version() {
                            updated.push(format!("{} to {}", entry.name, entry.version));
                            continue;
                        }
                        shown.lock().working = Some((entry.id.clone(), "Updating..."));
                        let list = shown.clone();
                        crate::invoke_on_event_loop(&config, &app_shutting_down, move || {
                            list.render();
                        });
                        // One that fails does not keep the others waiting.
                        match library.update(&index, &entry, tag) {
                            Ok(more) => {
                                updated.push(format!("{} to {}", entry.name, entry.version));
                                warnings.extend(more);
                            }
                            Err(error) => failed.push(format!("{}: {error}", entry.name)),
                        }
                    }
                    let done = if updated.is_empty() {
                        "No mod updated.".to_string()
                    } else {
                        format!("Updated {}.", updated.join(", "))
                    };
                    if failed.is_empty() {
                        Ok((done, warnings))
                    } else {
                        Err(format!("{done} Not updated: {}", failed.join("; ")))
                    }
                });
            }
            Action::Enable(id) => {
                let name = names(&view.lock(), std::slice::from_ref(&id));
                self.in_background((id.clone(), "Enabling..."), move |library, index, tag| {
                    let warnings = library.enable(&index, &id, tag)?;
                    Ok((format!("Enabled {name}."), warnings))
                });
            }
            Action::Disable(id) => view.disable(&id),
            Action::Uninstall(id) => view.uninstall(&id),
            Action::InstallFrom(found) => {
                // It shows there once installed.
                if let Some(ui) = view.ui.upgrade()
                    && view.tab() == CATALOG
                {
                    ui.invoke_select_mods_page(0);
                }
                let working = (found.id().to_string(), "Installing...");
                let done = format!("Installed {}", found.name_and_version());
                match found {
                    Elsewhere::Release(entry) => {
                        self.in_background(working, move |library, index, tag| {
                            let warnings = library.install_from_repository(&index, &entry, tag)?;
                            Ok((format!("{done} from {}.", entry.source), warnings))
                        });
                    }
                    Elsewhere::Zip(staged) => {
                        self.in_background(working, move |library, index, tag| {
                            let warnings = library.install_staged(&index, &staged, tag)?;
                            Ok((format!("{done} from a zip."), warnings))
                        });
                    }
                }
            }
        }
    }

    /// Runs `operation` on a thread with the index (an empty one when it is
    /// unavailable), then logs what it did and its warnings, or its error.
    /// `working`: the mod it runs on, and what its card, row or button shows
    /// meanwhile.
    fn in_background(
        &self,
        working: (String, &'static str),
        operation: impl FnOnce(&Library, Index, Option<u32>) -> Result<(String, Vec<String>), String>
        + Send
        + 'static,
    ) {
        let view = self.view();
        let Some(dir) = view.install_dir.clone() else {
            return;
        };
        let index = {
            let mut page = view.lock();
            page.working = Some(working);
            page.index.clone().unwrap_or(Index {
                entries: Vec::new(),
            })
        };
        if let Some(ui) = view.ui.upgrade() {
            ui.set_mods_busy(true);
        }
        view.render();
        let config = self.config.borrow().clone();
        let app_shutting_down = Arc::clone(&self.app_shutting_down);
        thread::spawn(move || {
            let tag = installed_tag(&dir);
            match operation(&Library::new(&dir), index, tag) {
                Ok((done, warnings)) => view.succeed(&done, &warnings),
                Err(error) => view.fail(error),
            }
            view.lock().working = None;
            crate::invoke_on_event_loop(&config, &app_shutting_down, move || {
                if let Some(ui) = view.ui.upgrade() {
                    ui.set_mods_busy(false);
                }
                view.rescan();
                view.render();
            });
        });
    }

    fn primary_action(&self) {
        let view = self.view();
        let action = {
            let page = view.lock();
            let Some(id) = view.selected_id(&page) else {
                return;
            };
            if !page.mods.iter().any(|m| m.id == id) {
                let Some(entry) = offered_entry(&page, &id) else {
                    return;
                };
                Action::Install(entry.clone())
            } else if page.enabled.contains(&id) {
                Action::Disable(id)
            } else {
                Action::Enable(id)
            }
        };
        self.ask(action);
    }
}

/// The page's state and window, which a thread can carry back to the UI
/// thread.
#[derive(Clone)]
struct View {
    ui: slint::Weak<AppWindow>,
    page: Shared,
    install_dir: Option<PathBuf>,
}

impl View {
    fn lock(&self) -> std::sync::MutexGuard<'_, Page> {
        self.page.lock().expect("mods page lock poisoned")
    }

    fn tab(&self) -> usize {
        self.ui
            .upgrade()
            .map_or(0, |ui| usize::from(ui.get_mods_page() == CATALOG as i32))
    }

    fn is_open(&self) -> bool {
        self.ui
            .upgrade()
            .is_some_and(|ui| ui.get_active_page() == MODS_PAGE)
    }

    /// Shows by the sidebar what the page has that it did not have when it
    /// was last open; while it is open, notes what it has.
    fn render_badge(&self) {
        let (Some(ui), Some(dir)) = (self.ui.upgrade(), &self.install_dir) else {
            return;
        };
        let open = ui.get_active_page() == MODS_PAGE;
        let mut page = self.lock();
        remember(&mut page, dir);
        let current = signals(&page);
        if open && page.noticed.as_ref() != Some(&current) {
            if let Err(error) = write_noticed(dir, &current) {
                log(dir, LogLevel::Warn, &format!("Mods: {error}"));
            }
            page.noticed = Some(current.clone());
        }
        let (text, kind) = badge(&page, &current);
        ui.set_mods_badge(text.into());
        ui.set_mods_badge_kind(kind);
    }

    /// Selects the list's `row`; false when there is none.
    fn select_row(&self, row: i32) -> bool {
        let tab = self.tab();
        let mut page = self.lock();
        let id = usize::try_from(row)
            .ok()
            .and_then(|row| page.rows.get(row).cloned());
        let found = id.is_some();
        page.selected[tab] = id;
        found
    }

    fn selected_id(&self, page: &Page) -> Option<String> {
        page.selected[self.tab()].clone()
    }

    /// Reads the folder again; the scan drops enabled ids whose folder is
    /// gone.
    fn rescan(&self) {
        let Some(dir) = &self.install_dir else {
            return;
        };
        let library = Library::new(dir);
        let pruned = library.prune_enabled();
        let scanned = library.scan();
        let order = library.order();
        match (pruned, scanned, order) {
            (Ok(_), Ok(mods), Ok(order)) => {
                let mut page = self.lock();
                page.mods = mods;
                page.order = order;
            }
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => self.fail(error),
        }
        let mut page = self.lock();
        page.enabled = library.enabled();
        page.tag = installed_tag(dir);
        drop(page);
        self.read_last_run();
    }

    fn read_last_run(&self) {
        if let Some(dir) = &self.install_dir {
            self.lock().last_run = last_run::read(&paths::mods_dir(dir));
        }
    }

    /// Logs what an action did and its warnings, and clears the last
    /// failure.
    fn succeed(&self, done: &str, warnings: &[String]) {
        if let Some(dir) = &self.install_dir {
            log(dir, LogLevel::Info, &format!("Mods: {done}"));
            for warning in warnings {
                log(dir, LogLevel::Warn, &format!("Mods: {warning}"));
            }
        }
        self.lock().error = None;
    }

    /// Logs an action's failure and shows it above the list.
    fn fail(&self, error: String) {
        if let Some(dir) = &self.install_dir {
            log(dir, LogLevel::Error, &format!("Mods: {error}"));
        }
        self.lock().error = Some(error);
    }

    fn disable(&self, id: &str) {
        let Some(dir) = &self.install_dir else {
            return;
        };
        let name = names(&self.lock(), &[id.to_string()]);
        match Library::new(dir).disable(id) {
            Ok(warnings) => {
                self.succeed(&format!("Disabled {name}."), &warnings);
                let mut page = self.lock();
                if page.hide_disabled {
                    page.kept.insert(id.to_string());
                }
            }
            Err(error) => self.fail(error),
        }
        self.rescan();
        self.render();
    }

    fn selected_update(&self) -> Option<Entry> {
        let page = self.lock();
        let id = self.selected_id(&page)?;
        let found = page.mods.iter().find(|m| m.id == id)?;
        update_for(&page, found).cloned()
    }

    fn uninstall(&self, id: &str) {
        let Some(dir) = &self.install_dir else {
            return;
        };
        let name = names(&self.lock(), &[id.to_string()]);
        match Library::new(dir).uninstall(id) {
            Ok(()) => self.succeed(&format!("Uninstalled {name}."), &[]),
            Err(error) => self.fail(error),
        }
        self.rescan();
        self.render();
    }

    fn move_selected(&self, delta: i32) {
        let Some(dir) = &self.install_dir else {
            return;
        };
        if self.ui.upgrade().is_some_and(|ui| ui.get_mods_busy()) {
            return;
        }
        let order = {
            let page = self.lock();
            let Some(id) = self.selected_id(&page) else {
                return;
            };
            let mut order = list_order(&page);
            let Some(at) = order.iter().position(|known| *known == id) else {
                return;
            };
            let Some(to) = move_target(&page, &order, at, delta) else {
                return;
            };
            order.swap(at, to);
            order
        };
        match Library::new(dir).set_order(&order) {
            Ok(()) => self.succeed(&format!("Order: {}.", order.join(", ")), &[]),
            Err(error) => self.fail(error),
        }
        self.rescan();
        self.render();
    }

    fn render(&self) {
        self.render_page();
        self.render_badge();
    }

    fn render_page(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let tab = self.tab();
        let mut page = self.lock();
        let installed_tag = page.tag;

        if let Some(dir) = &self.install_dir {
            remember(&mut page, dir);
            // Only while the page is open: a catalog never listed starts from
            // what it holds when the player first opens it, not from what the
            // index held when the launcher fetched it for the badge.
            let open = ui.get_active_page() == MODS_PAGE;
            let listed = tab == CATALOG && open;
            if open
                && note_new(&mut page, listed)
                && let Err(error) = write_seen(dir, page.seen.as_ref())
            {
                log(dir, LogLevel::Warn, &format!("Mods: {error}"));
            }
        }

        let rows: Vec<(String, ModCardView)> = if tab == CATALOG {
            catalog_rows(&page, installed_tag)
        } else {
            installed_rows(&page, installed_tag)
        };
        page.rows = rows.iter().map(|(id, _)| id.clone()).collect();
        let shown = page.rows.len();
        // A mod uninstalled from its page, or filtered out, closes it; not
        // one installed from its page while the Catalog lists the others.
        let selected = page.selected[tab].clone().filter(|id| {
            page.rows.contains(id) || (tab == CATALOG && hidden_as_installed(&page, id))
        });
        page.selected[tab] = selected.clone();
        if selected.is_none() {
            ui.set_mod_detail_open(false);
        }

        ui.set_mod_list_empty_text(
            if tab != CATALOG && page.mods.is_empty() {
                "No mod installed: find some in Catalog, or under More mods."
            } else if tab != CATALOG && page.hide_disabled && page.search[0].trim().is_empty() {
                "No mod is enabled: untick Hide disabled to see the others."
            } else if tab != CATALOG && page.hide_disabled {
                "No mod matches among those enabled: untick Hide disabled to search them all."
            } else if tab != CATALOG {
                "No mod matches."
            } else if page.fetching && page.index.is_none() {
                "Loading the index..."
            } else if page.index.is_none() {
                "The index could not be loaded: Refresh to try again, or see More mods."
            } else if page.hide_installed && page.search[CATALOG].trim().is_empty() {
                "Every mod of the catalog is installed: untick Hide installed to see them."
            } else if page.hide_installed {
                "No mod matches among those not installed: untick Hide installed to search them all."
            } else {
                "No mod matches. Not in the catalog? See More mods."
            }
            .into(),
        );
        ui.set_mods_hide_installed(page.hide_installed);
        ui.set_mods_hide_disabled(page.hide_disabled);
        ui.set_mod_entries(ModelRc::new(VecModel::from(
            rows.into_iter().map(|(_, view)| view).collect::<Vec<_>>(),
        )));
        // Only when they change: a list given again closes the one open.
        let sorts = SORTS[tab].iter().map(|(_, name)| SharedString::from(*name));
        if !ui.get_mod_sort_names().iter().eq(sorts.clone()) {
            ui.set_mod_sort_names(ModelRc::new(VecModel::from(sorts.collect::<Vec<_>>())));
        }
        ui.set_mod_sort(page.sort[tab] as i32);
        ui.set_mods_error(page.error.clone().unwrap_or_default().into());
        let (run_text, run_warning) = run_summary(&page);
        ui.set_mods_run_text(run_text.into());
        ui.set_mods_run_warning(run_warning);
        let confirm = page.confirm.as_ref();
        ui.set_mod_confirm_visible(confirm.is_some());
        ui.set_mod_confirm_title(confirm.map(|c| c.title.clone()).unwrap_or_default().into());
        ui.set_mod_confirm_text(confirm.map(|c| c.text.clone()).unwrap_or_default().into());
        ui.set_mod_confirm_button(confirm.map(|c| c.button.clone()).unwrap_or_default().into());
        let updates = page
            .mods
            .iter()
            .filter(|m| update_for(&page, m).is_some())
            .count();
        ui.set_mods_updates(updates as i32);
        ui.set_mods_installed_tab_text(
            match updates {
                0 => "Installed".to_string(),
                1 => "Installed · 1 update".to_string(),
                count => format!("Installed · {count} updates"),
            }
            .into(),
        );
        ui.set_mods_catalog_tab_text(
            match unseen(&page) {
                0 => "Catalog".to_string(),
                count => format!("Catalog · {count} new"),
            }
            .into(),
        );
        ui.set_mods_index_status(
            if tab == CATALOG {
                index_status(&page, shown)
            } else {
                installed_status(&page)
            }
            .into(),
        );

        let detail = selected
            .as_deref()
            .map(|id| detail(&page, id, installed_tag))
            .unwrap_or_default();
        ui.set_selected_mod_title(
            if detail.title.is_empty() {
                "No mod selected".to_string()
            } else {
                detail.title
            }
            .into(),
        );
        ui.set_selected_mod_description(detail.description.into());
        ui.set_selected_mod_author(detail.author.into());
        ui.set_selected_mod_stats(detail.stats.into());
        ui.set_selected_mod_owner(detail.owner.into());
        ui.set_selected_mod_folder_visible(detail.actions.installed);
        ui.set_selected_mod_tags(ModelRc::new(VecModel::from(detail.tags)));
        ui.set_selected_mod_blocks(ModelRc::new(VecModel::from(markdown_document(
            &detail.long_description,
        ))));
        ui.set_selected_mod_primary_text(detail.actions.primary.into());
        ui.set_selected_mod_primary_enabled(detail.actions.primary_enabled);
        ui.set_selected_mod_update_text(detail.actions.update.into());
        ui.set_selected_mod_uninstall_visible(detail.actions.installed);
        ui.set_selected_mod_repository_enabled(detail.actions.repository);
        ui.set_selected_mod_link(detail.actions.link.into());
    }
}

#[derive(Default)]
struct Detail {
    title: String,
    description: String,
    author: String,
    owner: String,
    /// What the index counts for it.
    stats: String,
    tags: Vec<ModTagView>,
    long_description: String,
    actions: Actions,
}

/// A mod's page, the same from either tab: the installed version, which is
/// what runs, else the one the index offers.
fn detail(page: &Page, id: &str, tag: Option<u32>) -> Detail {
    let installed = page.mods.iter().find(|m| m.id == id);
    let indexed = offered_entry(page, id);
    let mut detail = Detail {
        actions: actions(page, id),
        ..Detail::default()
    };

    let source = source_of(page, id);
    let (name, version, author, description, drh, uses) = match (installed, indexed) {
        (Some(m), _) => (
            m.name.clone(),
            m.version.clone(),
            m.author.clone(),
            m.description.clone(),
            m.drh.clone(),
            m.uses.clone(),
        ),
        (_, Some(entry)) => (
            entry.name.clone(),
            entry.version.clone(),
            entry.author.clone(),
            entry.description.clone(),
            entry.drh.clone(),
            entry.uses.clone(),
        ),
        (None, None) => return detail,
    };
    detail.title = format!("{name}  {version}");
    detail.description = description;

    (detail.author, detail.owner) = byline(&author, source.as_deref());
    if let (Some(index), Some(entry)) = (&page.index, indexed) {
        detail.stats = Stats::of(index, entry).line(&entry.version);
    }

    let issues = match installed {
        Some(m) => issues(page, m, tag),
        None => drh_issue(drh.as_deref(), &uses, tag).into_iter().collect(),
    };
    detail.tags = uses_tag(page, id, &uses)
        .into_iter()
        .chain(installed.map_or_else(Vec::new, |m| dependency_tags(page, m)))
        .chain(other_tags(installed.map(|m| m.origin.as_ref()), &issues))
        .chain(installed.map_or_else(Vec::new, |m| run_tags(page, m)))
        .collect();

    detail.long_description = match (installed, indexed) {
        // The index's text when the installed version came from it.
        (Some(m), _) => installed_entry(page, m)
            .filter(|_| m.origin == Some(Origin::Index))
            .map(|entry| entry.long_description.clone())
            .unwrap_or_else(|| readme_text(&m.folder)),
        (None, Some(entry)) => entry.long_description.clone(),
        (None, None) => String::new(),
    };

    detail
}

/// What can be done with a mod, on its page and in the menu of its card or
/// row.
#[derive(Default)]
struct Actions {
    primary: String,
    primary_enabled: bool,
    update: String,
    installed: bool,
    repository: bool,
    /// Its page on the website, empty when it has none.
    link: String,
}

/// An entry of that menu.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MenuChoice {
    Open,
    Primary,
    Update,
    Uninstall,
    CopyLink,
    Repository,
    Folder,
}

/// The menu for those actions, those that change the mod off while the page
/// is `busy`.
fn menu(actions: &Actions, busy: bool) -> Vec<(MenuChoice, MenuEntry)> {
    let entry = |choice, text: &str, enabled, apart| {
        let text = text.into();
        (
            choice,
            MenuEntry {
                text,
                enabled,
                apart,
            },
        )
    };
    let mut menu = vec![
        entry(MenuChoice::Open, "Open", true, false),
        entry(
            MenuChoice::Primary,
            &actions.primary,
            actions.primary_enabled && !busy,
            true,
        ),
    ];
    if !actions.update.is_empty() {
        menu.push(entry(MenuChoice::Update, &actions.update, !busy, false));
    }
    if actions.installed {
        menu.push(entry(MenuChoice::Uninstall, "Uninstall", !busy, false));
    }
    let mut apart = true;
    if !actions.link.is_empty() {
        menu.push(entry(MenuChoice::CopyLink, "Copy link", true, apart));
        apart = false;
    }
    if actions.repository {
        menu.push(entry(MenuChoice::Repository, "Repository", true, apart));
        apart = false;
    }
    if actions.installed {
        menu.push(entry(
            MenuChoice::Folder,
            "Open this mod's folder",
            true,
            apart,
        ));
    }
    menu
}

/// What can be done with the mod now.
fn actions(page: &Page, id: &str) -> Actions {
    let installed = page.mods.iter().find(|m| m.id == id);
    let (mut primary, mut update) = ("Install".to_string(), String::new());
    if let Some(m) = installed {
        let enabled = page.enabled.iter().any(|known| known == id);
        primary = if enabled { "Disable" } else { "Enable" }.to_string();
        update = update_for(page, m)
            .map(|entry| format!("Update to {}", entry.version))
            .unwrap_or_default();
    }
    // What runs on it shows on the button that started it.
    if let Some((_, doing)) = page.working.as_ref().filter(|(working, _)| working == id) {
        if *doing == "Updating..." {
            update = doing.to_string();
        } else {
            primary = doing.to_string();
        }
    }
    Actions {
        primary,
        primary_enabled: installed.is_some() || offered_entry(page, id).is_some(),
        update,
        installed: installed.is_some(),
        repository: repository_of(page, id).is_some(),
        link: website_page(page, id).unwrap_or_default(),
    }
}

/// The mod's page on the website, to share: only for a mod of the index, and
/// not for one installed from elsewhere, which may be another under its id.
fn website_page(page: &Page, id: &str) -> Option<String> {
    let installed = page.mods.iter().find(|m| m.id == id);
    let elsewhere = installed.is_some_and(|m| m.origin != Some(Origin::Index));
    let listed = !page.index.as_ref()?.versions(id).is_empty();
    (listed && !elsewhere).then(|| format!("{WEBSITE_MODS_URL}{id}/"))
}

/// Something that may keep a mod from working: a short label for its tag,
/// and the full message.
struct Issue {
    label: String,
    message: String,
    /// It may keep the mod from working, but often does not, and there is
    /// nothing to do about it yet: a yellow tag without ⚠, left out of the
    /// sidebar's badge and of the problems an action is confirmed for.
    warning: bool,
}

/// What may keep an installed mod from working. Its dependencies only
/// matter while it is enabled: enabling it installs them.
fn issues(page: &Page, m: &InstalledMod, tag: Option<u32>) -> Vec<Issue> {
    let mut issues = Vec::new();
    if let Some(problem) = &m.problem {
        issues.push(Issue {
            label: "mod.json".to_string(),
            message: format!("{problem}: the game may fail it."),
            warning: false,
        });
    }
    if let Some(reason) = yanked_reason(page, m) {
        issues.push(Issue {
            label: "withdrawn".to_string(),
            message: format!("This version was withdrawn from the index: {reason}"),
            warning: false,
        });
    }
    issues.extend(drh_issue(m.drh.as_deref(), &m.uses, tag));
    if !page.enabled.contains(&m.id) {
        return issues;
    }
    for (need, requirement) in &m.needs {
        let name = names(page, std::slice::from_ref(need));
        let issue = match page.mods.iter().find(|other| other.id == *need) {
            None => Issue {
                label: format!("needs {name}"),
                message: format!(
                    "Needs {name} {requirement}, which is not installed: the game fails it."
                ),
                warning: false,
            },
            Some(_) if !page.enabled.contains(need) => Issue {
                label: format!("needs {name}"),
                message: format!("Needs {name}, which is disabled: the game fails it."),
                warning: false,
            },
            Some(other)
                if !Version::parse(&other.version)
                    .is_some_and(|version| requirement.matches(version)) =>
            {
                Issue {
                    label: format!("{name} {}", other.version),
                    message: format!(
                        "Needs {name} {requirement}, and {name} {} is installed: it may not work.",
                        other.version
                    ),
                    warning: false,
                }
            }
            Some(_) => continue,
        };
        issues.push(issue);
    }
    issues
}

/// An `extends` / `replace` mod built for other DRH tags than the installed
/// one: a warning, as such a mod often still works, the authors' checks
/// only following DRH's releases.
fn drh_issue(drh: Option<&str>, uses: &[String], tag: Option<u32>) -> Option<Issue> {
    let tag = tag?;
    if uses.is_empty() {
        return None;
    }
    let built_for = drh.and_then(parse_tags);
    if built_for.is_some_and(|tags| tags.contains(&tag)) {
        return None;
    }
    let drh = drh.unwrap_or("no tag");
    Some(Issue {
        label: format!("DRH {drh}"),
        message: format!(
            "Built for DRH {drh}, and DRH {tag} is installed: a mod building on DRH's code often keeps working on the next versions, but may not."
        ),
        warning: true,
    })
}

/// Every installed mod in the user's order, the official `api` first: the
/// game starts a mod after what it needs anyway, and every mod needs it.
fn list_order(page: &Page) -> Vec<String> {
    let installed = |id: &String| page.mods.iter().any(|m| m.id == *id);
    let mut order: Vec<String> = page
        .order
        .iter()
        .filter(|id| installed(id))
        .cloned()
        .collect();
    let mut rest: Vec<&InstalledMod> = page
        .mods
        .iter()
        .filter(|m| !order.contains(&m.id))
        .collect();
    rest.sort_by_key(|m| m.name.to_lowercase());
    order.extend(rest.into_iter().map(|m| m.id.clone()));
    let (mut first, rest): (Vec<String>, Vec<String>) =
        order.into_iter().partition(|id| is_official(page, id));
    first.extend(rest);
    first
}

fn installed_rows(page: &Page, tag: Option<u32>) -> Vec<(String, ModCardView)> {
    let order = list_order(page);
    let search = &page.search[0];
    let sort = sort_of(page, 0);
    // Moving swaps with the neighbour in the order, which a search may hide
    // and another sort does not show. With only the enabled mods listed, the
    // neighbour is the one listed: see `move_target`.
    let reorderable = search.trim().is_empty() && sort == Sort::LoadOrder;
    let mut mods: Vec<&InstalledMod> = page
        .mods
        .iter()
        .filter(|m| matches(search, &m.name, &m.id, source_of(page, &m.id).as_deref()))
        .filter(|m| !hidden_as_disabled(page, &m.id))
        .collect();
    mods.sort_by_key(|m| order.iter().position(|id| *id == m.id));
    match sort {
        Sort::Name => {
            mods.sort_by_cached_key(|m| (name_rank(search, &m.name), m.name.to_lowercase()));
        }
        Sort::Updates => mods.sort_by_key(|m| update_for(page, m).is_none()),
        Sort::Problems => mods.sort_by_cached_key(|m| problem_rank(page, m, tag)),
        _ => {}
    }
    mods.into_iter()
        .map(|m| {
            let official = is_official(page, &m.id);
            let issues = issues(page, m, tag);
            let (author, owner) = byline(&m.author, source_of(page, &m.id).as_deref());
            let at = order.iter().position(|id| *id == m.id);
            let movable =
                |delta| at.is_some_and(|at| move_target(page, &order, at, delta).is_some());
            let status = match &page.working {
                Some((id, doing)) if *id == m.id => doing,
                _ if update_for(page, m).is_some() => "Update available",
                _ => "",
            };
            (
                m.id.clone(),
                ModCardView {
                    name: m.name.clone().into(),
                    version: m.version.clone().into(),
                    summary: m.description.clone().into(),
                    author: author.into(),
                    owner: owner.into(),
                    uses: uses_tag(page, &m.id, &m.uses).unwrap_or_default(),
                    tags: ModelRc::new(VecModel::from(
                        dependency_tags(page, m)
                            .into_iter()
                            .chain(other_tags(Some(m.origin.as_ref()), &issues))
                            .chain(run_tags(page, m))
                            .collect::<Vec<_>>(),
                    )),
                    status_kind: if status.is_empty() {
                        StatusKind::Neutral
                    } else {
                        StatusKind::Attention
                    },
                    status: status.into(),
                    downloads: SharedString::new(),
                    downloads_tip: SharedString::new(),
                    date: SharedString::new(),
                    is_new: false,
                    enabled: page.enabled.contains(&m.id),
                    orderable: !official && reorderable,
                    can_move_up: movable(-1),
                    can_move_down: movable(1),
                },
            )
        })
        .collect()
}

fn catalog_rows(page: &Page, tag: Option<u32>) -> Vec<(String, ModCardView)> {
    let Some(index) = &page.index else {
        return Vec::new();
    };
    let search = &page.search[CATALOG];
    let sort = sort_of(page, CATALOG);
    let mut ids: Vec<&str> = index
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let mut offered: Vec<(&Entry, Stats)> = ids
        .into_iter()
        .filter_map(|id| offered_entry(page, id))
        .filter(|entry| matches(search, &entry.name, &entry.id, Some(&entry.source)))
        .filter(|entry| !hidden_as_installed(page, &entry.id))
        .map(|entry| (entry, Stats::of(index, entry)))
        .collect();
    // By name, then by what the sort is on: mods equal there stay by name.
    offered.sort_by_cached_key(|(entry, _)| {
        (name_rank(search, &entry.name), entry.name.to_lowercase())
    });
    match sort {
        Sort::Updated => offered.sort_by(|(_, a), (_, b)| b.updated.cmp(&a.updated)),
        Sort::Added => offered.sort_by(|(_, a), (_, b)| b.added.cmp(&a.added)),
        Sort::Downloads => offered.sort_by_key(|(_, stats)| Reverse(stats.downloads)),
        Sort::VersionDownloads => {
            offered.sort_by_key(|(_, stats)| Reverse(stats.version_downloads));
        }
        _ => {}
    }
    offered
        .into_iter()
        .map(|(entry, stats)| {
            let installed = page.mods.iter().find(|m| m.id == entry.id);
            let (status, status_kind) = match (&page.working, installed) {
                (Some((id, doing)), _) if *id == entry.id => (*doing, StatusKind::Attention),
                (_, Some(m)) if update_for(page, m).is_some() => {
                    ("Update available", StatusKind::Attention)
                }
                (_, Some(_)) => ("Installed", StatusKind::Owned),
                (_, None) => ("", StatusKind::Neutral),
            };
            let (author, owner) = byline(&entry.author, Some(&entry.source));
            let issues: Vec<Issue> = drh_issue(entry.drh.as_deref(), &entry.uses, tag)
                .into_iter()
                .collect();
            // The date the list is sorted on, which the card has no room
            // for otherwise.
            let date = match sort {
                Sort::Updated => stats
                    .updated
                    .as_deref()
                    .and_then(day)
                    .map(|day| format!("Updated {day}")),
                Sort::Added => stats
                    .added
                    .as_deref()
                    .and_then(day)
                    .map(|day| format!("Added {day}")),
                _ => None,
            };
            (
                entry.id.clone(),
                ModCardView {
                    name: entry.name.clone().into(),
                    version: entry.version.clone().into(),
                    summary: entry.description.clone().into(),
                    author: author.into(),
                    owner: owner.into(),
                    uses: uses_tag(page, &entry.id, &entry.uses).unwrap_or_default(),
                    tags: ModelRc::new(VecModel::from(other_tags(None, &issues))),
                    status_kind,
                    status: status.into(),
                    downloads: stats.counts().into(),
                    downloads_tip: stats.downloads_text(&entry.version).into(),
                    date: date.unwrap_or_default().into(),
                    is_new: page.new.contains(&entry.id),
                    enabled: installed.is_some_and(|m| page.enabled.contains(&m.id)),
                    orderable: false,
                    can_move_up: false,
                    can_move_down: false,
                },
            )
        })
        .collect()
}

/// Whether the Installed list leaves `id` out as disabled, showing only the
/// enabled mods and those disabled since it does.
fn hidden_as_disabled(page: &Page, id: &str) -> bool {
    page.hide_disabled && !page.enabled.iter().any(|known| known == id) && !page.kept.contains(id)
}

/// Where the mod at `at` goes when moved up (-1) or down (1): the place of
/// the nearest mod the list shows that way, so that with only the enabled
/// mods listed a move still changes the order seen; the mods not listed keep
/// their places. None at an end, and above the official `api`.
fn move_target(page: &Page, order: &[String], at: usize, delta: i32) -> Option<usize> {
    let mut to = at.checked_add_signed(delta as isize)?;
    while hidden_as_disabled(page, order.get(to)?) {
        to = to.checked_add_signed(delta as isize)?;
    }
    (!is_official(page, &order[to])).then_some(to)
}

/// Whether the Catalog leaves `id` out as installed, listing only the mods
/// that are not.
fn hidden_as_installed(page: &Page, id: &str) -> bool {
    page.hide_installed && page.mods.iter().any(|m| m.id == id)
}

/// The ids the Catalog lists, whatever its search.
fn catalog_ids(page: &Page) -> BTreeSet<String> {
    page.index
        .iter()
        .flat_map(|index| &index.entries)
        .map(|entry| entry.id.as_str())
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .filter(|id| offered_entry(page, id).is_some())
        .map(str::to_string)
        .collect()
}

/// Marks the Catalog's mods added since the user last had it listed.
/// `listed`: they have it now, which makes those seen, and the ones marked
/// in place of any marked before: the tab's count is the marks to find.
/// True when what they have seen changed, to write it. By what was listed
/// rather than by date: a mod joins the index days after its release was
/// published.
fn note_new(page: &mut Page, listed: bool) -> bool {
    if page.index.is_none() {
        return false;
    }
    let ids = catalog_ids(page);
    let Some(seen) = &mut page.seen else {
        // The first time: all of it is what there was, none is new.
        page.seen = Some(ids);
        return true;
    };
    let added: BTreeSet<String> = ids.difference(seen).cloned().collect();
    if !listed || added.is_empty() {
        return false;
    }
    seen.extend(added.iter().cloned());
    page.new = added;
    true
}

/// How many of the Catalog's mods the user has not had listed yet.
fn unseen(page: &Page) -> usize {
    page.seen
        .as_ref()
        .map_or(0, |seen| catalog_ids(page).difference(seen).count())
}

/// Reads, once, what the page keeps in the install's data: the catalog's
/// mods seen, and what the badge had to show when the page was last open.
fn remember(page: &mut Page, install_dir: &Path) {
    if page.seen_read {
        return;
    }
    page.seen = read_seen(install_dir);
    page.noticed = read_noticed(install_dir);
    page.seen_read = true;
}

/// What the page has for the player, by key: `problem:` what may keep an
/// enabled mod from working (the yellow warnings aside) or what the last
/// game reported failing it; `update:` each update, with the version it
/// brings; `new:` the Catalog's mods not listed yet, for a player who has
/// mods of their own.
fn signals(page: &Page) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for m in &page.mods {
        if page.enabled.contains(&m.id) {
            for issue in issues(page, m, page.tag) {
                if !issue.warning {
                    keys.insert(format!("problem:{}:{}", m.id, issue.label));
                }
            }
            if let Some(status) = run_problem(page, m) {
                keys.insert(format!("problem:{}:{status}", m.id));
            }
        }
        if let Some(entry) = update_for(page, m) {
            keys.insert(format!("update:{}@{}", m.id, entry.version));
        }
    }
    let has_mods = page.mods.iter().any(|m| !is_official(page, &m.id));
    if has_mods && let Some(seen) = &page.seen {
        for id in catalog_ids(page).difference(seen) {
            keys.insert(format!("new:{id}"));
        }
    }
    keys
}

/// What the last game reported failing `m`, as `run_tags` shows it.
fn run_problem(page: &Page, m: &InstalledMod) -> Option<&'static str> {
    let run = report(page)?
        .mods
        .iter()
        .find(|run| run.id == m.id && run.version == m.version)?;
    match run.status.as_str() {
        "failed" => Some("failed"),
        "skipped" => Some("skipped"),
        _ => None,
    }
}

/// The sidebar's badge from `current`, the page's `signals`: those it did
/// not have when last open, the problems first, then the updates, then the
/// new mods, each as the page marks it (⚠, `Update`, `NEW`), without a
/// count: the page's tabs give the counts. A page never open since the
/// badge exists shows all it has, if the player had opened it before;
/// never at all, once DRH is installed, it is pointed at once with `NEW`,
/// until the player opens it.
fn badge(page: &Page, current: &BTreeSet<String>) -> (String, NavBadgeKind) {
    let opened_before = page.seen.is_some() || page.mods.iter().any(|m| !is_official(page, &m.id));
    let none = BTreeSet::new();
    let noticed = match &page.noticed {
        Some(noticed) => noticed,
        None if opened_before => &none,
        None if page.tag.is_some() => return ("NEW".to_string(), NavBadgeKind::Discover),
        None => return (String::new(), NavBadgeKind::None),
    };
    let fresh = |kind: &str| {
        current
            .iter()
            .filter(|key| key.starts_with(kind) && !noticed.contains(*key))
            .count()
    };
    let text = match (fresh("problem:"), fresh("update:"), fresh("new:")) {
        (problems, _, _) if problems > 0 => ("⚠", NavBadgeKind::Problem),
        (_, 1, _) => ("Update", NavBadgeKind::Attention),
        (_, updates, _) if updates > 1 => ("Updates", NavBadgeKind::Attention),
        (_, _, new) if new > 0 => ("NEW", NavBadgeKind::Discover),
        _ => ("", NavBadgeKind::None),
    };
    (text.0.to_string(), text.1)
}

#[derive(serde::Deserialize, serde::Serialize)]
struct NoticedFile {
    keys: BTreeSet<String>,
}

fn read_noticed(install_dir: &Path) -> Option<BTreeSet<String>> {
    let text = std::fs::read_to_string(paths::mods_noticed_file(install_dir)).ok()?;
    // One that no longer reads was still written: the page was open.
    Some(
        serde_json::from_str::<NoticedFile>(&text)
            .map(|file| file.keys)
            .unwrap_or_default(),
    )
}

fn write_noticed(install_dir: &Path, keys: &BTreeSet<String>) -> Result<(), String> {
    let path = paths::mods_noticed_file(install_dir);
    let text = serde_json::to_string_pretty(&NoticedFile { keys: keys.clone() })
        .map_err(|error| error.to_string())?;
    atomic_file::write(&path, text.as_bytes())
        .map_err(|error| format!("Could not write {}: {error}", path.display()))
}

#[derive(serde::Deserialize, serde::Serialize)]
struct SeenFile {
    ids: BTreeSet<String>,
}

fn read_seen(install_dir: &Path) -> Option<BTreeSet<String>> {
    let text = std::fs::read_to_string(paths::mod_catalog_seen_file(install_dir)).ok()?;
    serde_json::from_str::<SeenFile>(&text)
        .ok()
        .map(|file| file.ids)
}

fn write_seen(install_dir: &Path, seen: Option<&BTreeSet<String>>) -> Result<(), String> {
    let Some(ids) = seen else {
        return Ok(());
    };
    let path = paths::mod_catalog_seen_file(install_dir);
    let text = serde_json::to_string_pretty(&SeenFile { ids: ids.clone() })
        .map_err(|error| error.to_string())?;
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| atomic_file::write(&path, text.as_bytes()))
        .map_err(|error| format!("Could not write {}: {error}", path.display()))
}

/// The tab's sort.
fn sort_of(page: &Page, tab: usize) -> Sort {
    SORTS[tab]
        .get(page.sort[tab])
        .map_or(SORTS[tab][0].0, |(sort, _)| *sort)
}

/// Where a name stands for a search, by name: one that starts with it, one
/// that has it, then a mod found by its id or its account.
fn name_rank(search: &str, name: &str) -> u8 {
    let search = search.trim().to_lowercase();
    let name = name.to_lowercase();
    if name.starts_with(&search) {
        0
    } else if name.contains(&search) {
        1
    } else {
        2
    }
}

/// What the index counts for a mod, from GitHub when it was generated.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Stats {
    /// Every version's downloads together.
    downloads: Option<u64>,
    /// The offered version's.
    version_downloads: Option<u64>,
    /// When the offered version was published.
    updated: Option<String>,
    /// When the first version was.
    added: Option<String>,
}

impl Stats {
    /// Those of `offered`'s mod. GitHub writes every date the same way, so
    /// they compare as text.
    fn of(index: &Index, offered: &Entry) -> Self {
        let versions = || index.entries.iter().filter(|entry| entry.id == offered.id);
        Self {
            downloads: versions()
                .filter_map(|entry| entry.downloads)
                .reduce(u64::saturating_add),
            version_downloads: offered.downloads,
            updated: offered.published.clone(),
            added: versions().filter_map(|entry| entry.published.clone()).min(),
        }
    }

    /// A card's counter: every version's downloads, then the offered one's.
    fn counts(&self) -> String {
        match (self.downloads, self.version_downloads) {
            (Some(all), Some(version)) => format!("{} ({})", grouped(all), grouped(version)),
            (Some(all), None) => grouped(all),
            (None, _) => String::new(),
        }
    }

    /// The counter in words.
    fn downloads_text(&self, version: &str) -> String {
        match (self.downloads, self.version_downloads) {
            (Some(all), Some(of_version)) => format!(
                "{} in all, {} of version {version}",
                downloads(all),
                grouped(of_version)
            ),
            (Some(all), None) => format!("{} in all", downloads(all)),
            (None, _) => String::new(),
        }
    }

    /// A mod's page says all of it.
    fn line(&self, version: &str) -> String {
        let updated = self.updated.as_deref().and_then(day);
        let added = self.added.as_deref().and_then(day);
        let dates = match (updated, added) {
            (Some(updated), Some(added)) if updated != added => {
                format!("Updated {updated}, added {added}")
            }
            (Some(day), _) | (None, Some(day)) => format!("Published {day}"),
            (None, None) => String::new(),
        };
        [self.downloads_text(version), dates]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ")
    }
}

fn downloads(count_of: u64) -> String {
    match count_of {
        1 => "1 download".to_string(),
        many => format!("{} downloads", grouped(many)),
    }
}

/// `1,234,567`.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// The day of a date as GitHub writes it: `2026-11-16T23:26:40Z`.
fn day(published: &str) -> Option<&str> {
    let day = published.get(..10)?;
    day.bytes()
        .enumerate()
        .all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
        .then_some(day)
}

/// What the mod is to the others: needed by an enabled mod, or installed as
/// a dependency and needed no more. None on the official `api`.
fn dependency_tags(page: &Page, m: &InstalledMod) -> Vec<ModTagView> {
    if is_official(page, &m.id) {
        return Vec::new();
    }
    let needers: Vec<String> = needed_by(&page.mods, &m.id)
        .into_iter()
        .filter(|other| page.enabled.contains(other))
        .collect();
    let enabled = page.enabled.contains(&m.id);
    let tag = if !needers.is_empty() && !enabled {
        tag_view(
            "needed",
            &format!(
                "Disabled: the game fails {} until it is enabled.",
                names(page, &needers)
            ),
            ModTagKind::Problem,
        )
    } else if !needers.is_empty() {
        let tooltip = if m.dependency {
            format!("Installed as a dependency of {}.", names(page, &needers))
        } else {
            format!("Needed by {}.", names(page, &needers))
        };
        tag_view("dependency", &tooltip, ModTagKind::Info)
    } else if free_dependencies(page).contains(&m.id) {
        let tooltip = if enabled {
            "Installed as a dependency, and no enabled mod needs it any more: disable or uninstall it."
        } else {
            "Installed as a dependency, and no enabled mod needs it any more: uninstall it."
        };
        tag_view("not needed", tooltip, ModTagKind::Info)
    } else {
        return Vec::new();
    };
    vec![tag]
}

/// What the mod builds on; none on the official `api`.
fn uses_tag(page: &Page, id: &str, uses: &[String]) -> Option<ModTagView> {
    if is_official(page, id) {
        return None;
    }
    let (text, tooltip) = match uses_label(uses) {
        "replace" => (
            "replace",
            "Rewrites parts of DRH's code: it may break when DRH updates, and clash with other mods that rewrite the same parts.",
        ),
        "extends" => (
            "extends",
            "Builds on DRH's own code: it may break when DRH updates.",
        ),
        _ => (
            "API",
            "Only uses the API: it should keep working across DRH updates.",
        ),
    };
    Some(tag_view(text, tooltip, ModTagKind::Info))
}

/// "not reviewed" for an installed mod that is not from the index, then the
/// issues.
fn other_tags(installed_from: Option<Option<&Origin>>, issues: &[Issue]) -> Vec<ModTagView> {
    let mut tags = Vec::new();
    if let Some(origin) = installed_from
        && origin != Some(&Origin::Index)
    {
        let updated = matches!(origin, Some(Origin::Repository { .. }));
        tags.push(tag_view(
            "not reviewed",
            &format!(
                "{}: no one has reviewed its code{}. Only keep it if you trust where it comes from.",
                origin_text(origin),
                if updated {
                    ""
                } else {
                    ", and the launcher does not update it"
                }
            ),
            ModTagKind::Risk,
        ));
    }
    tags.extend(issues.iter().map(|issue| {
        if issue.warning {
            tag_view(&issue.label, &issue.message, ModTagKind::Warning)
        } else {
            tag_view(&issue.label, &issue.message, ModTagKind::Problem)
        }
    }));
    tags
}

fn tag_view(text: &str, tooltip: &str, kind: ModTagKind) -> ModTagView {
    ModTagView {
        text: text.into(),
        tooltip: tooltip.into(),
        kind,
    }
}

fn is_official(page: &Page, id: &str) -> bool {
    source_of(page, id).as_deref() == Some(OFFICIAL_API_SOURCE)
}

/// The mods installed as a dependency that nothing enabled needs, but the
/// official `api`, which needs no explaining.
fn free_dependencies(page: &Page) -> Vec<String> {
    unneeded(&page.mods, &page.enabled)
        .into_iter()
        .filter(|id| !is_official(page, id))
        .collect()
}

/// The version Install picks: the highest, one built for the installed DRH
/// tag first.
fn offered_entry<'a>(page: &'a Page, id: &str) -> Option<&'a Entry> {
    offered(page.index.as_ref()?, id, &[], page.tag)
}

/// The version the index offers with what every enabled mod needing it
/// accepts, when it is newer than the installed one; for a mod from its
/// repository, that repository's latest release.
fn update_for<'a>(page: &'a Page, installed: &InstalledMod) -> Option<&'a Entry> {
    let current = Version::parse(&installed.version)?;
    // One from its repository: that repository's latest release.
    if let Some(Origin::Repository { .. }) = installed.origin {
        return page
            .releases
            .get(&installed.id)
            .filter(|entry| entry.parsed_version() > Some(current));
    }
    if installed.origin != Some(Origin::Index) {
        return None;
    }
    let needed_by: Vec<_> = page
        .mods
        .iter()
        .filter(|m| page.enabled.contains(&m.id))
        .flat_map(|m| {
            m.needs
                .iter()
                .filter(|(id, _)| *id == installed.id)
                .map(|(_, requirement)| (m.id.clone(), *requirement))
        })
        .collect();
    offered(page.index.as_ref()?, &installed.id, &needed_by, page.tag)
        .filter(|entry| entry.parsed_version() > Some(current))
}

/// The index entry with the installed version's id and version.
fn installed_entry<'a>(page: &'a Page, installed: &InstalledMod) -> Option<&'a Entry> {
    page.index
        .as_ref()?
        .entries
        .iter()
        .find(|entry| entry.id == installed.id && entry.version == installed.version)
}

fn yanked_reason(page: &Page, installed: &InstalledMod) -> Option<String> {
    installed_entry(page, installed)?.yanked.clone()
}

/// The repository a mod comes from: its index entry's `source`, or the link
/// it was installed from.
fn source_of(page: &Page, id: &str) -> Option<String> {
    let installed = page.mods.iter().find(|m| m.id == id);
    if let Some(Some(Origin::Repository { url })) = installed.map(|m| &m.origin) {
        return Some(url.clone());
    }
    if let Some(m) = installed {
        if m.origin != Some(Origin::Index) {
            return None;
        }
        if let Some(source) = &m.source {
            return Some(source.clone());
        }
    }
    page.index
        .as_ref()?
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .map(|entry| entry.source.clone())
}

fn repository_of(page: &Page, id: &str) -> Option<String> {
    source_of(page, id).filter(|url| url.starts_with("https://"))
}

/// The author to show, then the GitHub account of the mod's repository: the
/// author alone without one, the account alone when they are the same.
fn byline(author: &str, source: Option<&str>) -> (String, String) {
    match source.and_then(repository::owner) {
        Some(owner) if owner.eq_ignore_ascii_case(author) => (String::new(), owner.to_string()),
        Some(owner) => (author.to_string(), owner.to_string()),
        None => (author.to_string(), String::new()),
    }
}

/// Whether `search` is in the mod's name, id or GitHub account; not its
/// `author`, which anyone can write.
fn matches(search: &str, name: &str, id: &str, source: Option<&str>) -> bool {
    let search = search.trim().to_lowercase();
    let owner = source.and_then(repository::owner).unwrap_or_default();
    search.is_empty()
        || [name, id, owner]
            .iter()
            .any(|text| text.to_lowercase().contains(&search))
}

/// Where `m` stands in Problems first, the lowest first: the most `⚠`
/// labels on its card, which ask for an action; then the most yellow
/// warnings, which say it may not work; then `replace`, `extends` and the
/// API, which a DRH update breaks the most easily first; then the version
/// published the longest ago, one the index does not date last. What the
/// card shows is what is counted, so a disabled mod, whose dependencies and
/// last game are not checked, sorts by its own labels. `not reviewed` is
/// about trusting a mod, not about it working, and is not counted.
fn problem_rank(
    page: &Page,
    m: &InstalledMod,
    tag: Option<u32>,
) -> (Reverse<usize>, Reverse<usize>, u8, bool, Option<String>) {
    let labels: Vec<ModTagView> = dependency_tags(page, m)
        .into_iter()
        .chain(other_tags(None, &issues(page, m, tag)))
        .chain(run_tags(page, m))
        .collect();
    let count = |kind: ModTagKind| labels.iter().filter(|label| label.kind == kind).count();
    let uses = if is_official(page, &m.id) {
        2
    } else {
        match uses_label(&m.uses) {
            "replace" => 0,
            "extends" => 1,
            _ => 2,
        }
    };
    let published = installed_entry(page, m).and_then(|entry| entry.published.clone());
    (
        Reverse(count(ModTagKind::Problem)),
        Reverse(count(ModTagKind::Warning)),
        uses,
        published.is_none(),
        published,
    )
}

/// The strongest of `uses`; stable only reads as `api`.
fn uses_label(uses: &[String]) -> &'static str {
    if uses.iter().any(|kind| kind == "replace") {
        "replace"
    } else if uses.iter().any(|kind| kind == "extends") {
        "extends"
    } else {
        "api"
    }
}

fn origin_text(origin: Option<&Origin>) -> &'static str {
    match origin {
        Some(Origin::Index) => "Installed from the index",
        Some(Origin::Zip) => "Installed from a zip",
        Some(Origin::Repository { .. }) => "Installed from its GitHub repository",
        None => "Copied into the mods folder",
    }
}

/// The mods' names, joined: the installed one's, else the index's, else
/// the id.
fn names(page: &Page, ids: &[String]) -> String {
    ids.iter()
        .map(|id| {
            let installed = page.mods.iter().find(|m| m.id == *id).map(|m| &m.name);
            let indexed = || {
                page.index
                    .as_ref()?
                    .entries
                    .iter()
                    .find(|entry| entry.id == *id)
                    .map(|entry| &entry.name)
            };
            installed.or_else(indexed).unwrap_or(id).clone()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What its README shows: all of it when its markers are malformed.
fn readme_text(folder: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(folder.join("README.md")) else {
        return String::new();
    };
    readme::shown(&text).unwrap_or(text)
}

/// The index's mods, and how many of them the list shows when not all.
fn index_status(page: &Page, shown: usize) -> String {
    let mods = page.index.as_ref().map(|index| {
        let mut ids: Vec<&str> = index
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    });
    let listed = |mods: usize| {
        if shown < mods {
            format!("{shown} of {}", count(mods, "mod"))
        } else {
            count(mods, "mod")
        }
    };
    match (page.fetching, &page.index_error, mods) {
        (true, _, _) => "Loading the index...".to_string(),
        (false, Some(_), Some(mods)) => format!("{}, offline copy", listed(mods)),
        (false, Some(_), None) => "Index unavailable".to_string(),
        (false, None, Some(mods)) => listed(mods),
        (false, None, None) => String::new(),
    }
}

/// How many mods are installed, and how many of them enabled; nothing
/// when none is, as the list says so.
fn installed_status(page: &Page) -> String {
    if page.mods.is_empty() {
        return String::new();
    }
    let enabled = page
        .mods
        .iter()
        .filter(|m| page.enabled.contains(&m.id))
        .count();
    format!("{}, {enabled} enabled", count(page.mods.len(), "mod"))
}

/// What an action changes besides its own mod, and the problems it adds:
/// each mod's issues it does not have yet, by label.
#[derive(Debug, Default)]
struct Consequences {
    /// Each other mod it installs, updates or enables.
    also: Vec<String>,
    problems: Vec<String>,
}

fn consequences(page: &Page, library: &Library, action: &Action) -> Result<Consequences, String> {
    let empty = Index {
        entries: Vec::new(),
    };
    let index = page.index.as_ref().unwrap_or(&empty);
    let without = |id: &str| -> Vec<String> {
        page.enabled
            .iter()
            .filter(|known| *known != id)
            .cloned()
            .collect()
    };
    if let Action::UpdateAll(entries) = action {
        return consequences_of_all(page, library, index, entries);
    }
    let plan = match action {
        Action::Install(entry) => Some((&entry.id, library.plan_install(index, entry, page.tag)?)),
        Action::Update(entry) => Some((&entry.id, library.plan_update(index, entry, page.tag)?)),
        Action::Enable(id) => Some((id, library.plan_enable(index, id, page.tag)?)),
        Action::InstallFrom(Elsewhere::Release(entry)) => {
            Some((&entry.id, library.plan_install(index, entry, page.tag)?))
        }
        Action::InstallFrom(Elsewhere::Zip(staged)) => {
            Some((&staged.id, library.plan_staged(index, staged, page.tag)?))
        }
        Action::Disable(_) | Action::Uninstall(_) | Action::UpdateAll(_) => None,
    };
    let also = plan
        .as_ref()
        .map(|(id, plan)| others_changed(page, id, &[], plan))
        .unwrap_or_default();
    let (mut mods, enabled) = match (action, plan) {
        (_, Some((_, plan))) => planned(page, plan),
        (Action::Uninstall(id), None) => (
            page.mods.iter().filter(|m| m.id != *id).cloned().collect(),
            without(id),
        ),
        (Action::Disable(id), None) => (page.mods.clone(), without(id)),
        (_, None) => (page.mods.clone(), page.enabled.clone()),
    };
    if let Action::InstallFrom(Elsewhere::Zip(staged)) = action {
        mods.retain(|m| m.id != staged.id);
        mods.push(staged.clone());
    }
    Ok(Consequences {
        also,
        problems: problems_after(page, mods, enabled),
    })
}

/// What updating every one of `entries` in turn would change besides them,
/// and the problems it would leave. Each is planned on what is installed
/// now: what an earlier one brings may spare a later one something.
fn consequences_of_all(
    page: &Page,
    library: &Library,
    index: &Index,
    entries: &[Entry],
) -> Result<Consequences, String> {
    let ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
    let mut also: Vec<String> = Vec::new();
    let mut after = Page {
        mods: page.mods.clone(),
        enabled: page.enabled.clone(),
        ..Page::default()
    };
    for entry in entries {
        let plan = library.plan_update(index, entry, page.tag)?;
        for change in others_changed(page, &entry.id, &ids, &plan) {
            if !also.contains(&change) {
                also.push(change);
            }
        }
        let (mods, enabled) = planned(&after, plan);
        after.mods = mods;
        for id in enabled {
            if !after.enabled.contains(&id) {
                after.enabled.push(id);
            }
        }
    }
    Ok(Consequences {
        also,
        problems: problems_after(page, after.mods, after.enabled),
    })
}

/// The issues the mods would have with `mods` installed and `enabled`
/// enabled, which they do not have now, by label.
fn problems_after(page: &Page, mods: Vec<InstalledMod>, enabled: Vec<String>) -> Vec<String> {
    let after = Page {
        index: page.index.clone(),
        mods,
        enabled,
        tag: page.tag,
        ..Page::default()
    };
    after
        .mods
        .iter()
        .flat_map(|m| {
            let known: Vec<String> = page
                .mods
                .iter()
                .find(|before| before.id == m.id)
                .map(|before| {
                    issues(page, before, page.tag)
                        .into_iter()
                        .map(|issue| issue.label)
                        .collect()
                })
                .unwrap_or_default();
            issues(&after, m, after.tag)
                .into_iter()
                .filter(|issue| !issue.warning)
                .filter(move |issue| !known.contains(&issue.label))
                .map(move |issue| format!("{}: {}", m.name, issue.message))
        })
        .collect()
}

/// Every update the Installed list offers, in the load order.
fn updates(page: &Page) -> Vec<Entry> {
    list_order(page)
        .iter()
        .filter_map(|id| page.mods.iter().find(|m| m.id == *id))
        .filter_map(|m| update_for(page, m).cloned())
        .collect()
}

/// The mods `plan` installs, updates or enables besides `id`, but the
/// official `api`, which every mod needs. `listed`: the mods whose update is
/// said already; one of them that the plan enables is still named.
fn others_changed(page: &Page, id: &str, listed: &[&str], plan: &Plan) -> Vec<String> {
    let mut also: Vec<String> = plan
        .entries
        .iter()
        .filter(|(entry, _)| {
            entry.id != id
                && !listed.contains(&entry.id.as_str())
                && entry.source != OFFICIAL_API_SOURCE
        })
        .map(
            |(entry, _)| match page.mods.iter().find(|m| m.id == entry.id) {
                Some(m) => format!("updates {} to {}", m.name, entry.version),
                None => format!("installs {} {}", entry.name, entry.version),
            },
        )
        .collect();
    also.extend(
        plan.enabled
            .iter()
            .filter(|other| {
                *other != id && !page.enabled.contains(other) && !is_official(page, other)
            })
            .filter_map(|other| page.mods.iter().find(|m| m.id == *other))
            .map(|m| format!("enables {}", m.name)),
    );
    also
}

/// The installed mods and enabled ids once `plan` is carried out.
fn planned(page: &Page, plan: Plan) -> (Vec<InstalledMod>, Vec<String>) {
    let mut mods = page.mods.clone();
    for (entry, as_dependency) in &plan.entries {
        match mods.iter_mut().find(|m| m.id == entry.id) {
            // An update keeps how the mod first came.
            Some(m) => *m = InstalledMod::planned(entry, m.dependency),
            None => mods.push(InstalledMod::planned(entry, *as_dependency)),
        }
    }
    (mods, plan.enabled)
}

/// What to ask before `action`: always before an uninstall, installing a
/// mod from elsewhere or updating them all, which the click alone does not
/// list, else only when it changes other mods or adds problems.
fn confirmation(page: &Page, action: &Action, consequences: &Consequences) -> Option<Confirm> {
    let Consequences { also, problems } = consequences;
    let uninstall = matches!(action, Action::Uninstall(_));
    let elsewhere = matches!(action, Action::InstallFrom(_));
    let all = matches!(action, Action::UpdateAll(_));
    if also.is_empty() && problems.is_empty() && !uninstall && !elsewhere && !all {
        return None;
    }
    let (title, verb) = match action {
        Action::Install(entry) => (format!("Install {}?", entry.name), "Install"),
        Action::Update(entry) => (
            format!("Update {} to {}?", entry.name, entry.version),
            "Update",
        ),
        Action::UpdateAll(entries) => {
            (format!("Update {}?", count(entries.len(), "mod")), "Update")
        }
        Action::Enable(id) => (
            format!("Enable {}?", names(page, std::slice::from_ref(id))),
            "Enable",
        ),
        Action::Disable(id) => (
            format!("Disable {}?", names(page, std::slice::from_ref(id))),
            "Disable",
        ),
        Action::Uninstall(id) => (
            format!("Uninstall {}?", names(page, std::slice::from_ref(id))),
            "Uninstall",
        ),
        Action::InstallFrom(found) => (format!("Install {}?", found.name_and_version()), "Install"),
    };
    let mut text = match action {
        Action::Uninstall(_) => "Its folder is deleted from the mods folder.".to_string(),
        Action::UpdateAll(entries) => entries
            .iter()
            .map(|entry| {
                let installed = page
                    .mods
                    .iter()
                    .find(|m| m.id == entry.id)
                    .map_or("", |m| m.version.as_str());
                format!("• {}  {installed} → {}", entry.name, entry.version)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Action::InstallFrom(found) => {
            let mut text =
                "No one has reviewed its code: only install it if you trust where it comes from."
                    .to_string();
            if let Some(old) = page.mods.iter().find(|m| m.id == found.id()) {
                text.push_str(&match (&old.origin, found) {
                    (Some(Origin::Index), Elsewhere::Zip(_)) => format!(
                        " It replaces {} {} from the catalog, which the launcher will no longer update.",
                        old.name, old.version
                    ),
                    (Some(Origin::Index), Elsewhere::Release(_)) => format!(
                        " It replaces {} {} from the catalog: the launcher will update it from this repository instead.",
                        old.name, old.version
                    ),
                    _ => format!(" It replaces the installed {} {}.", old.name, old.version),
                });
            }
            text
        }
        _ => String::new(),
    };
    if !also.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("This also:");
        for change in also {
            text.push_str(&format!("\n• {change}"));
        }
    }
    if !problems.is_empty() {
        if !text.is_empty() {
            // After an uninstall's one sentence, in the same paragraph.
            text.push_str(if uninstall && also.is_empty() {
                " "
            } else {
                "\n\n"
            });
        }
        text.push_str("This leaves these problems:");
        for problem in problems {
            text.push_str(&format!("\n• {problem}"));
        }
    }
    Some(Confirm {
        action: action.clone(),
        title,
        text,
        button: if problems.is_empty() {
            verb.to_string()
        } else {
            format!("{verb} anyway")
        },
    })
}

/// The game's report, unless it was written by another DRH than the
/// installed one.
fn report(page: &Page) -> Option<&LastRun> {
    page.last_run.as_ref().filter(|report| {
        // `21` or, from a preview, `21-preview.1`.
        let written_by = report.drh.as_deref().and_then(tag_number);
        page.tag.is_none() || written_by.is_none() || written_by == page.tag
    })
}

/// How the last game went with the mods, and whether that is a warning;
/// empty when there is nothing to say.
fn run_summary(page: &Page) -> (String, bool) {
    let stale = page.last_run.is_some() && report(page).is_none();
    match (page.game, report(page)) {
        _ if stale => (String::new(), false),
        (Game::Running, None) => ("Game starting...".to_string(), false),
        (Game::Running, Some(report)) if !report.ready => (
            format!("Game loading: {} started.", count(report.mods.len(), "mod")),
            false,
        ),
        (Game::Running, Some(report)) => (format!("Game running: {}.", outcome(report)), false),
        (Game::Exited, None) => (
            "The last game stopped before loading the mods.".to_string(),
            true,
        ),
        (_, Some(report)) if !report.ready => (
            "The last game stopped before it was ready.".to_string(),
            true,
        ),
        (_, Some(report)) => (
            format!("Last game: {}.", outcome(report)),
            report.mods.iter().any(|run| run.status != "ok"),
        ),
        (Game::None, None) => (String::new(), false),
    }
}

/// `N mods loaded`, then how many failed or were skipped.
fn outcome(report: &LastRun) -> String {
    let with = |status: &str| {
        report
            .mods
            .iter()
            .filter(|run| run.status == status)
            .count()
    };
    let mut text = format!("{} loaded", count(with("ok"), "mod"));
    for (status, label) in [("failed", "failed"), ("skipped", "skipped")] {
        if with(status) > 0 {
            text.push_str(&format!(", {} {label}", with(status)));
        }
    }
    text
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// What the last game reported of `m`: only while it is the version that
/// ran, and enabled.
fn run_tags(page: &Page, m: &InstalledMod) -> Vec<ModTagView> {
    let Some(run) = report(page)
        .and_then(|report| report.mods.iter().find(|run| run.id == m.id))
        .filter(|run| run.version == m.version && page.enabled.contains(&m.id))
    else {
        return Vec::new();
    };
    let reason = |text: &str| match &run.error {
        Some(error) => format!("{text}: {error}"),
        None => format!("{text}."),
    };
    let mut tags = Vec::new();
    match run.status.as_str() {
        "failed" => {
            let mut tooltip = reason("The last game failed it");
            if let Some(issue) = drh_issue(m.drh.as_deref(), &m.uses, page.tag) {
                tooltip.push_str(&format!(
                    " It was built for {}: that may be why.",
                    issue.label
                ));
            }
            tags.push(tag_view("failed", &tooltip, ModTagKind::Problem));
        }
        "skipped" => tags.push(tag_view(
            "skipped",
            &reason("The last game skipped it: its folder or mod.json was missing"),
            ModTagKind::Problem,
        )),
        _ => {}
    }
    match run.mode.as_deref() {
        // A warning: interpreted code is slower, and often broken. When it
        // broke the mod outright, `⚠ failed` says so.
        Some("interpreted") => tags.push(tag_view(
            "interpreted",
            &reason("Its code could not be compiled, so it ran interpreted: slower, and often broken"),
            ModTagKind::Warning,
        )),
        Some("mixed") => tags.push(tag_view(
            "mixed",
            &reason(
                "Part of its code could not be compiled, so that part ran interpreted: slower, and often broken",
            ),
            ModTagKind::Warning,
        )),
        _ => {}
    }
    tags
}

/// The latest release of each mod installed from its repository; what could
/// not be read is logged.
fn latest_releases(dir: &Path, library: &Library) -> BTreeMap<String, Entry> {
    let mods = library.scan().unwrap_or_default();
    let mut releases = BTreeMap::new();
    for m in &mods {
        let Some(Origin::Repository { url }) = &m.origin else {
            continue;
        };
        match repository::latest_entry(url) {
            Ok(entry) if entry.id == m.id => {
                releases.insert(m.id.clone(), entry);
            }
            Ok(entry) => log(
                dir,
                LogLevel::Warn,
                &format!(
                    "Mods: the latest release of {url} is {}, not {}.",
                    entry.id, m.id
                ),
            ),
            Err(error) => log(
                dir,
                LogLevel::Warn,
                &format!("Mods: could not check {} for updates: {error}", m.name),
            ),
        }
    }
    releases
}

fn log(install_dir: &Path, level: LogLevel, message: &str) {
    let _ = diagnostics::write(install_dir, level, message);
}

fn installed_tag(install_dir: &Path) -> Option<u32> {
    inspect_install(Some(install_dir))
        .installed_version
        .as_deref()
        .and_then(tag_number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::version::Requirement;

    fn installed(id: &str, version: &str, needs: &[(&str, &str)]) -> InstalledMod {
        InstalledMod {
            id: id.to_string(),
            folder: PathBuf::from(id),
            name: id.to_string(),
            version: version.to_string(),
            author: "me".to_string(),
            description: String::new(),
            drh: None,
            uses: Vec::new(),
            needs: needs
                .iter()
                .map(|(id, text)| (id.to_string(), Requirement::parse(text).unwrap()))
                .collect(),
            problem: None,
            origin: Some(Origin::Index),
            dependency: false,
            source: None,
        }
    }

    fn entry(id: &str, version: &str) -> Entry {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "version": version, "author": "me",
            "description": "d", "url": "https://example.com/m.zip",
            "size": 1, "sha256": "00", "source": "https://github.com/me/DRH-Mod-M"
        }))
        .unwrap()
    }

    #[test]
    fn offers_the_newest_version_the_enabled_mods_accept() {
        let page = Page {
            index: Some(Index {
                entries: vec![
                    entry("lib", "0.1.0"),
                    entry("lib", "0.1.2"),
                    entry("lib", "0.2.0"),
                ],
            }),
            mods: vec![
                installed("lib", "0.1.0", &[]),
                installed("mine", "1.0.0", &[("lib", "0.1")]),
            ],
            enabled: vec!["lib".to_string(), "mine".to_string()],
            ..Page::default()
        };
        let update = update_for(&page, &page.mods[0]).unwrap();
        assert_eq!(update.version, "0.1.2");

        let mut hand_copied = page.mods[0].clone();
        hand_copied.origin = None;
        assert!(update_for(&page, &hand_copied).is_none());
    }

    #[test]
    fn offers_in_a_mods_menu_what_its_page_does() {
        let page = Page {
            index: Some(Index {
                entries: vec![
                    entry("lib", "0.1.0"),
                    entry("lib", "0.1.2"),
                    entry("new", "1.0.0"),
                ],
            }),
            mods: vec![installed("lib", "0.1.0", &[]), {
                let mut copied = installed("copied", "1.0.0", &[]);
                copied.origin = None;
                copied
            }],
            enabled: vec!["lib".to_string()],
            ..Page::default()
        };
        let shown = |id| {
            menu(&actions(&page, id), false)
                .into_iter()
                .map(|(choice, entry)| {
                    assert!(entry.enabled);
                    (choice, entry.text.to_string())
                })
                .collect::<Vec<_>>()
        };
        let open = (MenuChoice::Open, "Open".to_string());
        let uninstall = (MenuChoice::Uninstall, "Uninstall".to_string());
        let repository = (MenuChoice::Repository, "Repository".to_string());
        let folder = (MenuChoice::Folder, "Open this mod's folder".to_string());
        let link = (MenuChoice::CopyLink, "Copy link".to_string());
        assert_eq!(
            shown("lib"),
            [
                open.clone(),
                (MenuChoice::Primary, "Disable".to_string()),
                (MenuChoice::Update, "Update to 0.1.2".to_string()),
                uninstall.clone(),
                link.clone(),
                repository.clone(),
                folder.clone(),
            ]
        );
        assert_eq!(
            shown("copied"),
            [
                open.clone(),
                (MenuChoice::Primary, "Enable".to_string()),
                uninstall,
                folder,
            ]
        );
        assert_eq!(
            shown("new"),
            [
                open,
                (MenuChoice::Primary, "Install".to_string()),
                link,
                repository,
            ]
        );

        let page = Page {
            working: Some(("lib".to_string(), "Updating...")),
            ..page
        };
        let busy = menu(&actions(&page, "lib"), true);
        assert_eq!(busy[2].1.text, "Updating...");
        let on: Vec<_> = busy
            .iter()
            .filter(|(_, entry)| entry.enabled)
            .map(|(choice, _)| *choice)
            .collect();
        assert_eq!(
            on,
            [
                MenuChoice::Open,
                MenuChoice::CopyLink,
                MenuChoice::Repository,
                MenuChoice::Folder
            ]
        );
    }

    #[test]
    fn links_to_the_website_for_the_mods_it_has() {
        let mut withdrawn = entry("gone", "1.0.0");
        withdrawn.yanked = Some("broken".to_string());
        let mut copied = installed("copied", "1.0.0", &[]);
        copied.origin = None;
        let page = Page {
            index: Some(Index {
                entries: vec![entry("lib", "0.1.0"), entry("copied", "1.0.0"), withdrawn],
            }),
            mods: vec![copied, installed("unlisted", "1.0.0", &[])],
            ..Page::default()
        };
        assert_eq!(
            website_page(&page, "lib").as_deref(),
            Some("https://drhlauncher.com/mods/lib/")
        );
        for id in ["copied", "gone", "unlisted"] {
            assert_eq!(website_page(&page, id), None, "{id}");
        }
        assert_eq!(website_page(&Page::default(), "lib"), None);
    }

    #[test]
    fn sorts_the_installed_mods_with_problems_first() {
        let dated = |id: &str, day: &str| Entry {
            published: Some(format!("2026-{day}T00:00:00Z")),
            ..entry(id, "1.0.0")
        };
        let using = |id: &str, kind: &str, drh: &str| {
            let mut m = installed(id, "1.0.0", &[]);
            m.uses = vec![kind.to_string()];
            m.drh = Some(drh.to_string());
            m
        };
        let ids = [
            "unknown", "recent", "ancient", "extender", "replacer", "old_tag", "broken",
        ];
        let mut page = Page {
            index: Some(Index {
                entries: vec![dated("ancient", "01-01"), dated("recent", "11-01")],
            }),
            mods: vec![
                installed("broken", "1.0.0", &[("gone", "1.0")]),
                using("old_tag", "extends", "14"),
                using("replacer", "replace", "15"),
                using("extender", "extends", "15"),
                installed("ancient", "1.0.0", &[]),
                installed("recent", "1.0.0", &[]),
                installed("unknown", "1.0.0", &[]),
            ],
            enabled: ids.map(String::from).to_vec(),
            // The load order the other way round, so it is not what sorts them.
            order: ids.map(String::from).to_vec(),
            tag: Some(15),
            ..Page::default()
        };
        page.sort[0] = sort_at(0, Sort::Problems);
        let listed: Vec<String> = installed_rows(&page, page.tag)
            .into_iter()
            .map(|(id, _)| id)
            .collect();

        // A missing dependency, then a mod built for DRH 14, then replace and
        // extends, then the API mods by the age of their version, the one the
        // index does not date last.
        assert_eq!(
            listed,
            [
                "broken", "old_tag", "replacer", "extender", "ancient", "recent", "unknown"
            ]
        );
    }

    #[test]
    fn badge_shows_what_came_since_the_page_was_last_open() {
        let mut page = Page {
            index: Some(Index {
                entries: vec![entry("lib", "0.1.0"), entry("lib", "0.1.2")],
            }),
            mods: vec![
                installed("lib", "0.1.0", &[]),
                installed("mine", "1.0.0", &[("lib", "0.1"), ("gone", "1.0")]),
            ],
            enabled: vec!["lib".to_string(), "mine".to_string()],
            seen: Some(["lib".to_string()].into()),
            noticed: Some(BTreeSet::new()),
            tag: Some(20),
            ..Page::default()
        };
        // A dependency missing comes before the update.
        assert_eq!(
            badge(&page, &signals(&page)),
            ("⚠".to_string(), NavBadgeKind::Problem)
        );

        // The page open: what it shows is noted, and the badge goes.
        page.noticed = Some(signals(&page));
        assert_eq!(
            badge(&page, &signals(&page)),
            (String::new(), NavBadgeKind::None)
        );

        // A newer version of the same mod: an update to show again.
        page.index
            .as_mut()
            .unwrap()
            .entries
            .push(entry("lib", "0.1.3"));
        assert_eq!(
            badge(&page, &signals(&page)),
            ("Update".to_string(), NavBadgeKind::Attention)
        );

        // A mod the catalog did not have, once the update was seen.
        page.noticed = Some(signals(&page));
        page.index
            .as_mut()
            .unwrap()
            .entries
            .extend([entry("fresh", "1.0.0"), entry("other", "1.0.0")]);
        assert_eq!(
            badge(&page, &signals(&page)),
            ("NEW".to_string(), NavBadgeKind::Discover)
        );

        // A problem that went away and came back is new again.
        page.noticed = Some(signals(&page));
        page.mods[1].needs.clear();
        page.noticed = Some(signals(&page));
        page.mods[1].needs = installed("mine", "1.0.0", &[("gone", "1.0")]).needs;
        assert_eq!(
            badge(&page, &signals(&page)),
            ("⚠".to_string(), NavBadgeKind::Problem)
        );

        // Several updates: the word says it, the Installed tab counts them.
        page.noticed = Some(BTreeSet::new());
        let updates = BTreeSet::from(["update:a@1.0.1".to_string(), "update:b@2.0.0".to_string()]);
        assert_eq!(
            badge(&page, &updates),
            ("Updates".to_string(), NavBadgeKind::Attention)
        );
    }

    #[test]
    fn counts_the_last_game_failing_a_mod_and_not_another_drh_tag() {
        let mut meter = installed("meter", "1.0.0", &[]);
        meter.uses = vec!["extends".to_string()];
        meter.drh = Some("14".to_string());
        let mut page = Page {
            mods: vec![meter],
            enabled: vec!["meter".to_string()],
            noticed: Some(BTreeSet::new()),
            tag: Some(15),
            ..Page::default()
        };
        assert!(signals(&page).is_empty());
        let tags = other_tags(None, &issues(&page, &page.mods[0], page.tag));
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].text, "DRH 14");
        assert_eq!(tags[0].kind, ModTagKind::Warning);

        page.last_run = Some(
            last_run::parse(
                r#"{"drh": "15", "ready": true, "mods": [
                    {"id": "meter", "version": "1.0.0", "status": "failed", "error": "Unknown identifier: Hub"}
                ]}"#,
            )
            .unwrap(),
        );
        assert_eq!(
            signals(&page),
            BTreeSet::from(["problem:meter:failed".to_string()])
        );
        let failed = run_tags(&page, &page.mods[0]);
        assert_eq!(
            failed[0].tooltip,
            "The last game failed it: Unknown identifier: Hub It was built for DRH 14: that may be why."
        );
    }

    #[test]
    fn points_once_at_a_page_never_open() {
        let mut page = Page {
            index: Some(Index {
                entries: vec![entry("fresh", "1.0.0")],
            }),
            tag: Some(20),
            ..Page::default()
        };
        assert_eq!(
            badge(&page, &signals(&page)),
            ("NEW".to_string(), NavBadgeKind::Discover)
        );
        // DRH not installed: no mods to play yet.
        page.tag = None;
        assert_eq!(badge(&page, &signals(&page)).1, NavBadgeKind::None);
        // Open before the badge existed: only what the page has.
        page.tag = Some(20);
        page.seen = Some(BTreeSet::new());
        assert_eq!(badge(&page, &signals(&page)).1, NavBadgeKind::None);
        // Without mods of their own, new mods are not pointed at either.
        assert!(signals(&page).is_empty());
    }

    #[test]
    fn reads_a_report_a_preview_wrote_as_its_tag() {
        let written_by = |drh: &str| {
            last_run::parse(&format!(r#"{{"drh": "{drh}", "ready": true, "mods": []}}"#)).unwrap()
        };
        let mut page = Page {
            tag: Some(20),
            last_run: Some(written_by("21-preview.1")),
            ..Page::default()
        };
        assert!(report(&page).is_none());
        page.last_run = Some(written_by("20"));
        assert!(report(&page).is_some());
    }

    #[test]
    fn offers_a_version_built_for_the_installed_tag() {
        let built_for = |version: &str, drh: &str| Entry {
            uses: vec!["extends".to_string()],
            drh: Some(drh.to_string()),
            ..entry("meter", version)
        };
        let mut page = Page {
            index: Some(Index {
                entries: vec![built_for("2.0.0", "13"), built_for("2.1.0", "14")],
            }),
            mods: vec![installed("meter", "2.0.0", &[])],
            enabled: vec!["meter".to_string()],
            tag: Some(13),
            ..Page::default()
        };
        assert_eq!(offered_entry(&page, "meter").unwrap().version, "2.0.0");
        assert!(update_for(&page, &page.mods[0]).is_none());

        page.tag = Some(14);
        assert_eq!(offered_entry(&page, "meter").unwrap().version, "2.1.0");
        assert!(update_for(&page, &page.mods[0]).is_some());
    }

    #[test]
    fn shows_the_owner_next_to_a_different_author() {
        let source = Some("https://github.com/Tutez64/DRH-Mod-API");
        let pair = |author: &str, owner: &str| (author.to_string(), owner.to_string());
        assert_eq!(byline("Tutez", source), pair("Tutez", "Tutez64"));
        assert_eq!(byline("tutez64", source), pair("", "Tutez64"));
        assert_eq!(byline("Someone", None), pair("Someone", ""));
    }

    #[test]
    fn searches_the_account_not_the_author() {
        let source = Some("https://github.com/Tutez64/DRH-Mod-API");
        assert!(matches("tutez6", "API", "api", source));
        assert!(matches(" Party ", "Party Board", "party_board", None));
        assert!(!matches("tutez", "Mine", "mine", None));
    }

    #[test]
    fn hides_the_arrows_while_searching() {
        let mut page = library_page();
        let orderable = |page: &Page| {
            installed_rows(page, None)
                .iter()
                .map(|(id, row)| (id.clone(), row.orderable))
                .collect::<Vec<_>>()
        };
        assert!(orderable(&page).iter().all(|(_, orderable)| *orderable));
        page.search[0] = "mine".to_string();
        assert_eq!(orderable(&page), [("mine".to_string(), false)]);
    }

    #[test]
    fn the_installed_list_can_show_only_the_enabled_mods() {
        let mut page = library_page();
        page.enabled.retain(|id| id != "mine");
        let order = list_order(&page);
        assert_eq!(order, ["lib", "mine", "other"]);
        // Each row: its id, and whether it can go up, then down.
        let rows = |page: &Page| {
            installed_rows(page, None)
                .into_iter()
                .map(|(id, row)| {
                    assert!(row.orderable);
                    (id, row.can_move_up, row.can_move_down)
                })
                .collect::<Vec<_>>()
        };
        let row = |id: &str, up, down| (id.to_string(), up, down);
        assert_eq!(
            rows(&page),
            [
                row("lib", false, true),
                row("mine", true, true),
                row("other", true, false)
            ]
        );

        // A move goes past the mod that is not listed, which keeps its place.
        page.hide_disabled = true;
        assert_eq!(
            rows(&page),
            [row("lib", false, true), row("other", true, false)]
        );
        assert_eq!(move_target(&page, &order, 0, 1), Some(2));
        assert_eq!(move_target(&page, &order, 2, -1), Some(0));
        assert_eq!(move_target(&page, &order, 2, 1), None);

        // One disabled from this list stays in it until the list is left.
        page.enabled.retain(|id| id != "other");
        page.kept.insert("other".to_string());
        assert_eq!(
            rows(&page),
            [row("lib", false, true), row("other", true, false)]
        );
        page.kept.clear();
        assert_eq!(rows(&page), [row("lib", false, false)]);
    }

    #[test]
    fn hides_the_arrows_in_another_order_than_the_load_order() {
        let mut page = library_page();
        page.index = Some(Index {
            entries: vec![entry("other", "1.0.0"), entry("other", "1.1.0")],
        });
        let rows = |page: &Page| {
            installed_rows(page, None)
                .iter()
                .map(|(id, row)| (id.clone(), row.orderable))
                .collect::<Vec<_>>()
        };
        let all = |ids: [&str; 3], orderable: bool| ids.map(|id| (id.to_string(), orderable));
        assert_eq!(rows(&page), all(["lib", "mine", "other"], true));
        // Updates first: `other` has one. The rest stays in the load order.
        page.sort[0] = sort_at(0, Sort::Updates);
        assert_eq!(rows(&page), all(["other", "lib", "mine"], false));
        page.order = ["other", "mine", "lib"].map(String::from).to_vec();
        page.sort[0] = sort_at(0, Sort::Name);
        assert_eq!(rows(&page), all(["lib", "mine", "other"], false));
    }

    /// A catalog of mods named after their id, each version with its
    /// downloads and the day of November 2026 it was published.
    fn counted_page(versions: &[(&str, &str, u64, u32)]) -> Page {
        Page {
            index: Some(Index {
                entries: versions
                    .iter()
                    .map(|(id, version, downloads, day)| Entry {
                        downloads: Some(*downloads),
                        published: Some(format!("2026-11-{day:02}T10:00:00Z")),
                        ..entry(id, version)
                    })
                    .collect(),
            }),
            ..Page::default()
        }
    }

    #[test]
    fn a_tab_starts_in_the_sort_the_config_names_when_it_has_it() {
        for (tab, sorts) in SORTS.iter().enumerate() {
            for (at, (sort, _)) in sorts.iter().enumerate() {
                assert_eq!(saved_sort(tab, sort.key()), at);
            }
        }
        // None chosen yet, another version's, the other tab's.
        assert_eq!(saved_sort(CATALOG, ""), 0);
        assert_eq!(saved_sort(CATALOG, "stars"), 0);
        assert_eq!(saved_sort(CATALOG, Sort::LoadOrder.key()), 0);
        assert_eq!(SORTS[0][0].0, Sort::LoadOrder);
        assert_eq!(SORTS[CATALOG][0].0, Sort::Downloads);
    }

    /// Where a tab lists `sort`.
    fn sort_at(tab: usize, sort: Sort) -> usize {
        SORTS[tab]
            .iter()
            .position(|(known, _)| *known == sort)
            .unwrap()
    }

    fn catalog_ids(page: &Page) -> Vec<String> {
        catalog_rows(page, None)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    #[test]
    fn sorts_the_catalog_by_date_and_by_downloads() {
        let mut page = counted_page(&[
            ("busy", "1.0.0", 50, 1),
            ("busy", "1.1.0", 40, 5),
            ("busy", "1.2.0", 4, 20),
            ("fresh", "1.0.0", 30, 12),
            ("steady", "1.0.0", 60, 3),
        ]);
        let mut uncounted = entry("alone", "1.0.0");
        uncounted.source = "https://github.com/me/DRH-Mod-Alone".to_string();
        page.index.as_mut().unwrap().entries.push(uncounted);
        let sorted = |page: &mut Page, sort: Sort| {
            page.sort[CATALOG] = sort_at(CATALOG, sort);
            catalog_ids(page)
        };

        // The catalog starts with the most downloaded; a mod the index
        // counts nothing for comes last.
        assert_eq!(catalog_ids(&page), ["busy", "steady", "fresh", "alone"]);
        assert_eq!(sort_of(&page, CATALOG), Sort::Downloads);
        assert_eq!(
            sorted(&mut page, Sort::Name),
            ["alone", "busy", "fresh", "steady"]
        );
        assert_eq!(
            sorted(&mut page, Sort::Updated),
            ["busy", "fresh", "steady", "alone"]
        );
        assert_eq!(
            sorted(&mut page, Sort::Added),
            ["fresh", "steady", "busy", "alone"]
        );
        assert_eq!(
            sorted(&mut page, Sort::Downloads),
            ["busy", "steady", "fresh", "alone"]
        );
        assert_eq!(
            sorted(&mut page, Sort::VersionDownloads),
            ["steady", "fresh", "busy", "alone"]
        );

        // The card says the date it is sorted on, and its downloads.
        page.sort[CATALOG] = sort_at(CATALOG, Sort::Updated);
        let rows = catalog_rows(&page, None);
        let (_, busy) = &rows[0];
        assert_eq!(busy.date, "Updated 2026-11-20");
        assert_eq!(busy.downloads, "94 (4)");
        assert_eq!(
            busy.downloads_tip,
            "94 downloads in all, 4 of version 1.2.0"
        );
        let (_, alone) = &rows[3];
        assert_eq!((alone.date.as_str(), alone.downloads.as_str()), ("", ""));
        page.sort[CATALOG] = sort_at(CATALOG, Sort::Name);
        assert_eq!(catalog_rows(&page, None)[1].1.date, "");
    }

    #[test]
    fn marks_the_mods_added_since_the_catalog_was_last_listed() {
        let mut page = counted_page(&[("old", "1.0.0", 5, 1), ("older", "1.0.0", 9, 2)]);
        let marked = |page: &Page| {
            catalog_rows(page, None)
                .into_iter()
                .filter(|(_, row)| row.is_new)
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        };
        // The first time, on whichever tab: all of it is what there was.
        assert!(note_new(&mut page, false));
        assert_eq!((unseen(&page), page.new.len()), (0, 0));

        // Two mods join the index, one of them installed already; a new
        // version of a known mod is not a new mod.
        let entries = &mut page.index.as_mut().unwrap().entries;
        entries.extend([
            entry("fresh", "1.0.0"),
            entry("mine", "1.0.0"),
            entry("old", "1.1.0"),
        ]);
        page.mods = vec![installed("mine", "1.0.0", &[])];
        assert!(!note_new(&mut page, false));
        assert_eq!(unseen(&page), 2);

        // Listed: seen from then on, and marked for as long as no other
        // mod comes.
        assert!(note_new(&mut page, true));
        assert_eq!(unseen(&page), 0);
        assert!(!note_new(&mut page, true));
        assert!(!note_new(&mut page, false));
        assert_eq!(marked(&page), ["fresh", "mine"]);
        assert!(page.seen.as_ref().unwrap().contains("fresh"));

        // Another one comes while the Installed list is shown: the tab
        // counts it alone, and it alone is marked once the Catalog is.
        let entries = &mut page.index.as_mut().unwrap().entries;
        entries.push(entry("later", "1.0.0"));
        assert!(!note_new(&mut page, false));
        assert_eq!(unseen(&page), 1);
        assert_eq!(marked(&page), ["fresh", "mine"]);
        assert!(note_new(&mut page, true));
        assert_eq!(unseen(&page), 0);
        assert_eq!(marked(&page), ["later"]);

        // The next time it starts: what was seen is read, nothing is new.
        let mut next = Page {
            index: page.index.clone(),
            seen: page.seen.clone(),
            ..Page::default()
        };
        assert!(!note_new(&mut next, false));
        assert_eq!((unseen(&next), next.new.len()), (0, 0));

        // Without an index, nothing is said to be seen.
        let mut offline = Page::default();
        assert!(!note_new(&mut offline, true));
        assert!(offline.seen.is_none());
    }

    #[test]
    fn keeps_what_was_seen_in_the_install() {
        let install = tempfile::tempdir().unwrap();
        assert_eq!(read_seen(install.path()), None);
        let seen: BTreeSet<String> = ["api", "lib"].map(String::from).into();
        write_seen(install.path(), Some(&seen)).unwrap();
        assert_eq!(read_seen(install.path()), Some(seen));
        std::fs::write(paths::mod_catalog_seen_file(install.path()), "not json").unwrap();
        assert_eq!(read_seen(install.path()), None);
    }

    #[test]
    fn the_catalog_can_list_only_the_mods_not_installed() {
        let mut page = counted_page(&[
            ("have", "1.0.0", 9, 1),
            ("miss", "1.0.0", 5, 2),
            ("want", "1.0.0", 1, 3),
        ]);
        page.mods = vec![installed("have", "1.0.0", &[])];
        assert_eq!(catalog_ids(&page), ["have", "miss", "want"]);
        page.hide_installed = true;
        assert_eq!(catalog_ids(&page), ["miss", "want"]);
        assert!(hidden_as_installed(&page, "have"));
        assert!(!hidden_as_installed(&page, "miss"));
        // With the search.
        page.search[CATALOG] = "wan".to_string();
        assert_eq!(catalog_ids(&page), ["want"]);
        // The new mods are counted whatever the list leaves out.
        assert_eq!(super::catalog_ids(&page).len(), 3);
    }

    #[test]
    fn a_search_by_name_starts_with_the_names_closest_to_it() {
        let mut page = counted_page(&[
            ("dungeon_map", "1.0.0", 9, 1),
            ("map", "1.0.0", 1, 2),
            ("other", "1.0.0", 5, 3),
        ]);
        for entry in &mut page.index.as_mut().unwrap().entries {
            entry.name = entry.id.replace('_', " ");
        }
        // Found by its account, not its name.
        page.index.as_mut().unwrap().entries[2].source =
            "https://github.com/mapper/DRH-Mod-Other".to_string();
        page.search[CATALOG] = "Map".to_string();
        page.sort[CATALOG] = sort_at(CATALOG, Sort::Name);
        assert_eq!(catalog_ids(&page), ["map", "dungeon_map", "other"]);
        // Another sort is the one asked for.
        page.sort[CATALOG] = sort_at(CATALOG, Sort::Downloads);
        assert_eq!(catalog_ids(&page), ["dungeon_map", "other", "map"]);
    }

    #[test]
    fn says_what_the_index_counts_for_a_mod() {
        let page = counted_page(&[
            ("busy", "1.0.0", 1200, 1),
            ("busy", "1.1.0", 34, 20),
            ("fresh", "1.0.0", 1, 12),
        ]);
        let index = page.index.as_ref().unwrap();
        let line = |id: &str| {
            let entry = offered_entry(&page, id).unwrap();
            Stats::of(index, entry).line(&entry.version)
        };
        assert_eq!(
            line("busy"),
            "1,234 downloads in all, 34 of version 1.1.0  ·  Updated 2026-11-20, added 2026-11-01"
        );
        assert_eq!(
            line("fresh"),
            "1 download in all, 1 of version 1.0.0  ·  Published 2026-11-12"
        );
        assert_eq!(Stats::default().line("1.0.0"), "");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(day("2026-11-16T23:26:40Z"), Some("2026-11-16"));
        assert_eq!(day("yesterday at noon"), None);
    }

    fn library_page() -> Page {
        let mut lib = installed("lib", "0.1.0", &[]);
        lib.dependency = true;
        Page {
            mods: vec![
                lib,
                installed("mine", "1.0.0", &[("lib", "0.1")]),
                installed("other", "1.0.0", &[]),
            ],
            enabled: ["lib", "mine", "other"].map(String::from).to_vec(),
            ..Page::default()
        }
    }

    #[test]
    fn asks_before_what_breaks_another_mod() {
        let page = library_page();
        let library = Library::new(Path::new("unused"));
        let found = consequences(&page, &library, &Action::Disable("lib".to_string())).unwrap();
        assert!(found.also.is_empty());
        assert_eq!(
            found.problems,
            ["mine: Needs lib, which is disabled: the game fails it."]
        );
        assert!(confirmation(&page, &Action::Disable("lib".to_string()), &found).is_some());

        let none = consequences(&page, &library, &Action::Disable("other".to_string())).unwrap();
        assert!(none.problems.is_empty());
        assert!(confirmation(&page, &Action::Disable("other".to_string()), &none).is_none());
        assert!(confirmation(&page, &Action::Uninstall("other".to_string()), &none).is_some());
    }

    #[test]
    fn asks_before_updating_them_all_and_lists_them() {
        let mut page = library_page();
        page.index = Some(Index {
            entries: vec![
                entry("other", "1.0.0"),
                entry("other", "1.1.0"),
                entry("lib", "0.1.0"),
                entry("lib", "0.1.2"),
                entry("mine", "1.0.0"),
            ],
        });
        page.order = ["other", "lib", "mine"].map(String::from).to_vec();
        let all = updates(&page);
        let listed: Vec<String> = all
            .iter()
            .map(|entry| format!("{} {}", entry.id, entry.version))
            .collect();
        // In the load order; `mine` has none.
        assert_eq!(listed, ["other 1.1.0", "lib 0.1.2"]);

        // Nothing installed there: the plans only read the folder.
        let library = Library::new(Path::new("no-such-install"));
        let action = Action::UpdateAll(all);
        let found = consequences(&page, &library, &action).unwrap();
        // Each is in the list: none is something the others also change.
        assert!(found.also.is_empty(), "{:?}", found.also);
        assert!(found.problems.is_empty(), "{:?}", found.problems);
        let asked = confirmation(&page, &action, &found).unwrap();
        assert_eq!(asked.title, "Update 2 mods?");
        assert_eq!(asked.text, "• other  1.0.0 → 1.1.0\n• lib  0.1.0 → 0.1.2");
        assert_eq!(asked.button, "Update");

        // One alone is still not asked about.
        let one = Action::Update(entry("other", "1.1.0"));
        let found = consequences(&page, &library, &one).unwrap();
        assert!(confirmation(&page, &one, &found).is_none());

        // A listed mod's update is not said twice, but that another one
        // enables it is: `other` 1.2.0 needs `lib`, which is disabled.
        page.enabled.retain(|id| id != "lib" && id != "mine");
        page.index.as_mut().unwrap().entries.push(Entry {
            dependencies: [("lib".to_string(), "0.1".to_string())].into(),
            ..entry("other", "1.2.0")
        });
        let action = Action::UpdateAll(updates(&page));
        let found = consequences(&page, &library, &action).unwrap();
        assert_eq!(found.also, ["enables lib"]);
        let asked = confirmation(&page, &action, &found).unwrap();
        assert_eq!(
            asked.text,
            "• other  1.0.0 → 1.2.0\n• lib  0.1.0 → 0.1.2\n\nThis also:\n• enables lib"
        );
    }

    #[test]
    fn asks_before_installing_more_but_not_for_another_drh_tag() {
        let meter = Entry {
            uses: vec!["extends".to_string()],
            drh: Some("14".to_string()),
            api: Some("0.1".to_string()),
            dependencies: [("lib".to_string(), "1.0".to_string())].into(),
            ..entry("meter", "1.0.0")
        };
        let page = Page {
            index: Some(Index {
                entries: vec![
                    meter.clone(),
                    entry("lib", "1.0.2"),
                    Entry {
                        source: OFFICIAL_API_SOURCE.to_string(),
                        ..entry("api", "0.1.1")
                    },
                ],
            }),
            tag: Some(13),
            ..Page::default()
        };
        // Nothing installed: the plan only reads the folder.
        let library = Library::new(Path::new("no-such-install"));
        let action = Action::Install(meter);
        let found = consequences(&page, &library, &action).unwrap();
        assert_eq!(found.also, ["installs lib 1.0.2"]);
        // Built for DRH 14 with DRH 13 installed: a warning on its tags, not
        // a problem to confirm.
        assert!(found.problems.is_empty());
        let asked = confirmation(&page, &action, &found).unwrap();
        assert_eq!(asked.button, "Install");
        assert_eq!(asked.text, "This also:\n• installs lib 1.0.2");
    }

    #[test]
    fn always_asks_before_a_mod_from_elsewhere() {
        let page = Page {
            mods: vec![installed("mine", "1.0.0", &[])],
            ..Page::default()
        };
        let action = Action::InstallFrom(Elsewhere::Release(entry("mine", "1.1.0")));
        let asked = confirmation(&page, &action, &Consequences::default()).unwrap();
        assert_eq!(asked.title, "Install mine 1.1.0?");
        assert_eq!(
            asked.text,
            "No one has reviewed its code: only install it if you trust where it comes from. It replaces mine 1.0.0 from the catalog: the launcher will update it from this repository instead."
        );
        assert_eq!(asked.button, "Install");
    }

    #[test]
    fn updates_a_mod_from_its_repository_latest_release() {
        let mut mine = installed("mine", "1.0.0", &[]);
        mine.origin = Some(Origin::Repository {
            url: "https://github.com/me/DRH-Mod-M".to_string(),
        });
        let mut page = Page {
            index: Some(Index {
                entries: vec![entry("mine", "2.0.0")],
            }),
            mods: vec![mine],
            ..Page::default()
        };
        assert!(update_for(&page, &page.mods[0]).is_none());
        page.releases
            .insert("mine".to_string(), entry("mine", "1.1.0"));
        assert_eq!(update_for(&page, &page.mods[0]).unwrap().version, "1.1.0");
    }

    #[test]
    fn counts_the_mods_of_each_tab() {
        let mut page = Page {
            index: Some(Index {
                entries: vec![
                    entry("lib", "1.0.0"),
                    entry("lib", "1.1.0"),
                    entry("mine", "1.0.0"),
                ],
            }),
            ..Page::default()
        };
        assert_eq!(index_status(&page, 2), "2 mods");
        assert_eq!(index_status(&page, 1), "1 of 2 mods");
        assert_eq!(installed_status(&page), "");
        page.index_error = Some("offline".to_string());
        assert_eq!(index_status(&page, 2), "2 mods, offline copy");
        page.mods = vec![
            installed("lib", "1.0.0", &[]),
            installed("mine", "1.0.0", &[]),
        ];
        page.enabled = vec!["mine".to_string()];
        assert_eq!(installed_status(&page), "2 mods, 1 enabled");
    }

    #[test]
    fn shows_an_installed_mod_as_installed() {
        let page = Page {
            index: Some(Index {
                entries: vec![entry("mine", "1.0.0"), entry("mine", "1.1.0")],
            }),
            mods: vec![installed("mine", "1.0.0", &[])],
            enabled: vec!["mine".to_string()],
            ..Page::default()
        };
        let shown = detail(&page, "mine", None);
        assert_eq!(shown.title, "mine  1.0.0");
        assert_eq!(shown.actions.primary, "Disable");
        assert_eq!(shown.actions.update, "Update to 1.1.0");
        assert!(shown.actions.installed);
    }

    fn reported(ready: bool, drh: &str) -> LastRun {
        last_run::parse(&format!(
            r#"{{"drh": "{drh}", "ready": {ready}, "mods": [
                {{"id": "mine", "version": "1.0.0", "status": "failed", "error": "boom"}},
                {{"id": "other", "version": "1.0.0", "status": "ok", "mode": "mixed",
                  "error": "2 modules left interpreted"}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn sums_up_the_last_game() {
        let mut page = Page {
            tag: Some(13),
            ..library_page()
        };
        assert_eq!(run_summary(&page), (String::new(), false));
        page.game = Game::Running;
        assert_eq!(run_summary(&page).0, "Game starting...");
        page.last_run = Some(reported(false, "13"));
        assert_eq!(run_summary(&page).0, "Game loading: 2 mods started.");
        page.game = Game::Exited;
        assert_eq!(
            run_summary(&page),
            (
                "The last game stopped before it was ready.".to_string(),
                true
            )
        );
        page.last_run = Some(reported(true, "13"));
        assert_eq!(
            run_summary(&page),
            ("Last game: 1 mod loaded, 1 failed.".to_string(), true)
        );
        page.last_run = None;
        assert_eq!(
            run_summary(&page),
            (
                "The last game stopped before loading the mods.".to_string(),
                true
            )
        );
        // Written by another DRH: it says nothing of this one.
        page.last_run = Some(reported(true, "12"));
        assert_eq!(run_summary(&page), (String::new(), false));
    }

    #[test]
    fn labels_what_the_last_game_reported() {
        let mut page = Page {
            tag: Some(13),
            last_run: Some(reported(true, "13")),
            ..library_page()
        };
        let text = |page: &Page, id: &str| {
            let m = page.mods.iter().find(|m| m.id == id).unwrap();
            run_tags(page, m)
                .iter()
                .map(|tag| tag.text.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(text(&page, "mine"), ["failed"]);
        assert_eq!(text(&page, "other"), ["mixed"]);
        assert!(text(&page, "lib").is_empty());
        // Partly interpreted: a warning, not a problem for the sidebar.
        let other = page.mods.iter().find(|m| m.id == "other").unwrap();
        assert_eq!(run_tags(&page, other)[0].kind, ModTagKind::Warning);
        assert!(!signals(&page).iter().any(|key| key.contains("other")));

        // Another version than the one that ran, or disabled since.
        page.mods[1].version = "1.1.0".to_string();
        assert!(text(&page, "mine").is_empty());
        page.enabled.retain(|id| id != "other");
        assert!(text(&page, "other").is_empty());
    }

    #[test]
    fn labels_what_a_mod_is_to_the_others() {
        let text = |page: &Page, id: &str| {
            let m = page.mods.iter().find(|m| m.id == id).unwrap();
            dependency_tags(page, m)
                .iter()
                .map(|tag| tag.text.to_string())
                .collect::<Vec<_>>()
        };
        let mut page = library_page();
        assert_eq!(text(&page, "lib"), ["dependency"]);
        assert!(text(&page, "other").is_empty());

        page.enabled.retain(|id| id != "lib");
        assert_eq!(text(&page, "lib"), ["needed"]);

        page.enabled.retain(|id| id != "mine");
        assert_eq!(text(&page, "lib"), ["not needed"]);
    }
}
