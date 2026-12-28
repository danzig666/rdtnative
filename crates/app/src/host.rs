//! The app's `machine::Host`: screen arguments, effects, messages and views, plus the `Rig` the
//! dispatcher drives (mounting screens, running Reddit requests on worker threads, per-frame
//! preparation). Same shape as ytnative's `host.rs`, with Reddit's state.

use crate::screens;
use crate::store::{self, FeedKey, FeedState, Field, HiddenPost, Incoming, Message, PhoneView, PostItem, SignInView, Store, SubAbout, ThreadState, TypePhoneView};
use plx_machine::machine::{
    Addr, Canon, Chrome, Cx, Effects, EntryId, Handled, Host, InputOwner, InstanceId, LogicalState, MachineId, RequestId, ScreenId,
    TimerId,
};
use plx_machine::present::Present;
use plx_ui::dispatch::{CxParts, Rig, Split};
use plx_ui::frame::Budget;
use plx_ui::screen::{Mounter, ReturnState, Screen, ScreenArg};
use rd_core::comments::{self, Node};
use rd_core::config::{self, ApiConfig};
use rd_core::listing::{self, CommentSort, Feed};
use rd_core::media::{self, Media};
use rd_core::model::{self, Post, Subreddit};
use rd_core::ratelimit::Priority;
use rd_core::session::{AuthLost, Saved, Session};
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

pub struct RdHost;

/// What a typed text is for (the on-screen keyboard's target).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typing {
    Api(Field),
    Search { sub: Option<String> },
    GoToSub,
    FindSub,
    ImgurId,
    FilterWord,
    FilterSub,
    /// A reply to this fullname (a post or a comment), on post `post`.
    Reply { parent: String, post: String },
    SignInCode,
    /// The subreddit the idle screen shows.
    IdleSub,
    /// The number or link of a device to share with.
    SyncCode,
    SyncPassword,
    /// The code of a recovery sheet.
    SyncSheet,
    DeviceName(crate::devices::Key),
    /// The server where devices meet for that.
    SyncServer,
}

/// The pop-up menus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// Actions on a post.
    Post(String),
    /// Actions on a comment (`1`) of post `0`; `2`: its page has new comments to go to.
    Comment(String, String, bool),
    /// Sort of a feed.
    Sort(FeedKey),
    /// Time range of a feed.
    Time(FeedKey),
    /// Comment sort of a post.
    CommentSort(String),
    /// Actions on a subreddit; `1`: opened on that subreddit's own feed (its info page's "Open
    /// r/x" goes back to it).
    Sub(String, bool),
    /// One settings option's values.
    Option(&'static str),
    /// Confirm being an adult before showing NSFW unblurred.
    AdultCheck,
    /// Links in a post or comment: (post id, comment name or empty).
    Links(String, String),
    /// A newer release was found: install it now?
    Update,
    /// "Are you sure?" before something that cannot be taken back; Cancel comes first.
    Confirm(Confirm),
    /// Offer to sign in: right after the API settings were saved (`true`, on their page), or for
    /// a vote or save while signed out.
    SignInPrompt(bool),
    /// Switch to another account on this TV (from the side menu).
    Accounts,
    /// The subreddits opened lately (from the side menu).
    RecentSubs,
    /// Slideshow or video channel of a feed, from post `1` (the one focused).
    Play(FeedKey, Option<String>),
}

/// What a [`MenuKind::Confirm`] asks about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    /// Sign out of the account in use (it is forgotten on this TV).
    SignOut,
    /// Remove this account (not the one in use) from the TV.
    Remove(String),
    ClearRead,
    /// Save API settings with a new client ID: every account is signed out.
    NewClientId,
    /// Stop sharing with other devices.
    SyncLeave,
    /// End the access of another device: its key and name.
    RemoveDevice(crate::devices::Key, String),
    /// Make another access code. The present one stops working.
    NewSheet,
}

/// What a navigation entry shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RdArg {
    /// The start page: the side menu and a feed.
    Home,
    /// A feed opened on its own (a subreddit, a user, search results).
    Feed(Feed),
    /// A post with its comments; optionally scrolled to one comment.
    Post { id: String, comment: Option<String> },
    /// Full-screen pictures (a gallery from item `index`), video posters, links.
    Viewer { id: String, index: usize },
    /// A comment's pictures (or a linked one) full screen; `post`: where they came from.
    Pictures { post: String, title: String, items: Vec<rd_core::media::Inline> },
    /// A link opened on the TV: an article in reader mode, else a QR code to open it on a phone.
    /// `post`: the post it came from (Right in reader mode goes to its comments).
    Link { url: String, post: Option<String> },
    /// A link's text in reader mode, also where links open as web pages.
    Reader { url: String, post: Option<String> },
    Settings,
    SettingsPage(usize),
    /// Filters, favourites: lists the user edits.
    Lists,
    About,
    /// Settings › Reddit API: client ID, redirect URI, user agent; typed here or on a phone.
    ApiSettings,
    /// The on-screen keyboard.
    Type(Typing),
    Subs,
    SignIn,
    Inbox,
    Menu(MenuKind),
    /// Full-screen video: (stream URL, title, loops).
    Play { url: String, title: String, looping: bool },
    /// A post opened for its comments: focus starts on the first comment.
    PostComments { id: String },
    /// Settings › Accounts: the accounts on this TV.
    Accounts,
    /// Settings › Sync with other devices.
    Sync,
    /// Settings › Sync › Earlier versions: the times, or what was different at one of them.
    Earlier,
    EarlierAt(i64),
    /// Settings › Sync › Access code: makes one and shows it.
    Sheet,
    /// Settings › Sync › Devices, and one of them.
    Devices,
    Device(crate::devices::Key),
    /// One inbox message in full (by fullname).
    Message(String),
    /// A subreddit's info page: numbers, rules, sidebar. `from_feed`: opened from that
    /// subreddit's own feed, which "Open r/x" goes back to.
    SubInfo { sub: String, from_feed: bool },
    /// A user's profile: karma and age over their posts and comments.
    Profile(String),
    /// Subreddits, opened on the signed-in user's custom feeds.
    CustomFeeds,
    /// A feed's pictures and videos one after another, from post `start`.
    Slideshow { key: FeedKey, start: Option<String>, mode: screens::slideshow::ShowMode },
}

impl ScreenArg for RdArg {
    fn chrome(&self) -> Chrome {
        Chrome::None
    }
    fn id(&self) -> ScreenId {
        ScreenId(match self {
            RdArg::Home => 1,
            RdArg::ApiSettings => 2,
            RdArg::Type(_) => 3,
            RdArg::Feed(_) => 4,
            RdArg::Post { .. } => 5,
            RdArg::Viewer { .. } => 6,
            RdArg::Pictures { .. } => 47,
            RdArg::Link { .. } => 7,
            RdArg::Reader { .. } => 48,
            RdArg::Settings => 8,
            RdArg::SettingsPage(_) => 9,
            RdArg::Lists => 10,
            RdArg::About => 11,
            RdArg::Subs => 12,
            RdArg::SignIn => 13,
            RdArg::Inbox => 14,
            RdArg::Menu(_) => 15,
            RdArg::Play { .. } => 16,
            RdArg::PostComments { .. } => 30,
            RdArg::Accounts => 45,
            RdArg::Message(_) => 46,
            RdArg::Sync => 49,
            RdArg::Earlier => 50,
            RdArg::EarlierAt(_) => 51,
            RdArg::Sheet => 52,
            RdArg::Devices => 53,
            RdArg::Device(_) => 54,
            RdArg::SubInfo { .. } => 40,
            RdArg::Profile(_) => 41,
            RdArg::CustomFeeds => 42,
            RdArg::Slideshow { .. } => 20,
        })
    }
    fn title(&self) -> Option<&str> {
        None
    }
    fn same_instance(&self, other: &Self) -> bool {
        self == other
    }
}

impl LogicalState for RdArg {
    fn write(&self, c: &mut Canon) {
        c.u32(self.id().0);
        c.str(&format!("{self:?}"));
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!("{self:?}"));
    }
}

pub enum RdFx {
    Toast(String),
    /// The keyboard changed a field of the draft.
    SetField(Field, String),
    /// Validate the draft; when it is valid, save it and connect.
    SaveApi,
    /// Open / close the one-time phone form for the API settings.
    PhoneStart,
    PhoneStop,
    /// Open / close the keyboard's "Type on phone" form, starting from `text`.
    TypePhoneStart { target: Typing, text: String },
    TypePhoneStop,
    /// Load a feed (again when `reload`), or its next page.
    LoadFeed { key: FeedKey, reload: bool },
    MoreFeed(FeedKey),
    /// Load a thread: `id` is its key (`store::thread_key`). A cached one older than a few
    /// minutes, or only a preview's, loads again; a reload in the same sort keeps what is open.
    LoadThread { id: String, sort: Option<CommentSort>, reload: bool },
    /// Live mode: fetch the thread again in the background and merge in what is new.
    RefreshThread { id: String },
    /// The feed's preview pane: a post's few top comments, at prefetch priority.
    PrefetchThread { id: String },
    /// Fetch a "load more comments" row (`post` is the thread key).
    MoreComments { post: String, more_id: String },
    /// Open or close a comment thread (`post` is the thread key).
    ToggleComment { post: String, name: String },
    /// The post's page goes to the first new comment after `name` (`post` is the thread key).
    NextNew { post: String, name: String },
    /// The user saw a post's whole thread, loaded at `at` (Unix seconds), with `comments`.
    MarkSeen { id: String, at: i64, comments: i64 },
    /// Resolve an Imgur page of a post through Imgur's API.
    ResolveImgur(String),
    LoadAbout(String),
    /// The signed-in user's custom feeds.
    LoadMultis,
    /// A subreddit's about and rules for its info page (again when `reload`).
    LoadSubInfo { sub: String, reload: bool },
    /// A user's profile (again when `reload`).
    LoadProfile { name: String, reload: bool },
    /// A tab of a user's listing (again when `reload`), or its next page.
    LoadUserItems { key: FeedKey, reload: bool },
    MoreUserItems(FeedKey),
    LoadSubs { mine: bool },
    SearchSubs(String),
    /// 1 up, 0 clear, -1 down.
    Vote { fullname: String, dir: i8 },
    Save { fullname: String, on: bool },
    Hide { id: String },
    Subscribe { sub: String, on: bool },
    Reply { parent: String, post: String, text: String },
    /// Keep the unsent reply to `parent` (an empty one drops the draft).
    SetDraft { parent: String, text: String },
    /// A post was opened: remember it as read.
    MarkRead(String),
    SetPref(&'static str, String),
    /// Change the user's lists (favourites, filters, history).
    EditPrefs(fn(&mut crate::prefs::Prefs, &str), String),
    /// A subreddit's feed was opened: it goes first in the recent subreddits.
    VisitSub(String),
    /// A post's page was left here (thread key): the next visit opens where it was.
    KeepPlace(String, crate::store::ThreadPlace),
    /// Fetch a web link's article for reader mode (again, if it failed before; `true`: even if it
    /// is there, a fresh copy).
    LoadArticle(String, bool),
    /// How far a link was read in reader mode (scroll in px).
    KeepReadAt(String, f32),
    /// A typed text arrived for `Typing`.
    Typed(Typing, String),
    SignInStart,
    SignInStop,
    /// Sign in with the TV's own browser, opened on Reddit's approve page.
    SignInOnTv,
    SignOut,
    /// Use another account on this TV ("" browses without an account).
    SwitchAccount(String),
    /// Forget an account on this TV (signs it out with Reddit too).
    RemoveAccount(String),
    LoadInbox,
    ClearReadHistory,
    Play { url: String, looping: bool },
    StopVideo,
    PauseVideo,
    SeekVideo(i64),
    /// Speed, quality, loop, replay, the play and pause keys.
    VideoControl(crate::player::Control),
    /// Sound off (true) or on for the playing video.
    MuteVideo(bool),
    /// Play a YouTube video in ytnative (or LG's YouTube app).
    OpenYouTube(String),
    /// Open a web address in the TV's browser.
    OpenBrowser(String),
    /// Open a reddit.com share link (resolved in the background, then opened).
    OpenShare(String),
    /// Put the post hidden last back (Yellow, while its toast offers it).
    UndoHide,
    /// The page of the sharing is open: it hears of news.
    SyncShown,
    /// Show a number for another device and wait for it, or make the vault.
    /// `true`: this is the first device.
    SyncStart(bool),
    /// The user saw the same number on both. `true` adds this TV's lists to the shared ones.
    SyncConfirm(bool),
    SyncDecline,
    SyncUseRestored,
    SyncStop,
    SyncDisconnect,
    /// End the access of another device.
    RemoveDevice(crate::devices::Key),
    /// The page of the recovery sheet opened: show the present one, if this TV knows it.
    ShowSheet,
    /// Make a recovery sheet. An earlier one stops working.
    MakeSheet,
    /// The page left a sheet that it had shown, or a problem.
    ForgetSheet,
    /// Read the earlier versions of what is shared.
    LoadEarlier,
    /// Make these records what they were at a time.
    RestoreEarlier(i64, BTreeSet<kybisis_client::RecordKey>),
}

/// How long Yellow can undo a hide.
const HIDE_UNDO_MS: u32 = 5000;

pub enum RdMsg {
    /// The store changed (a page arrived, the phone sent the settings).
    Changed,
}

#[derive(Clone, Copy)]
pub struct Views<'a> {
    pub store: &'a Store,
    pub now_ms: u32,
    /// The kind of page under this one (set for a page's prepare and draw; `None` at the root).
    pub beneath: Option<ScreenId>,
}

#[derive(Default)]
pub struct Init;
impl LogicalState for Init {
    fn write(&self, _: &mut Canon) {}
    fn probe(&self, _: &mut String) {}
}

impl Host for RdHost {
    type Arg = RdArg;
    type Fx = RdFx;
    type Msg = RdMsg;
    type Elem = u32;
    type Views<'a> = Views<'a>;
    type Init = Init;
    type Memory = ();
    fn views_over<'a>(views: Self::Views<'a>, beneath: Option<ScreenId>) -> Self::Views<'a> {
        Views { beneath, ..views }
    }
}

#[derive(Default)]
struct Mount {
    /// The posts mounted pages show (a post, its pictures, its menus): kept when the store
    /// drops posts no feed lists.
    open: Vec<(InstanceId, String)>,
}

/// The post a page shows, if any.
fn post_of(arg: &RdArg) -> Option<&str> {
    match arg {
        RdArg::Post { id, .. } | RdArg::PostComments { id } | RdArg::Viewer { id, .. } | RdArg::Pictures { post: id, .. } => Some(id),
        // Comment menus carry a thread key ("post" or "post/comment").
        RdArg::Menu(MenuKind::Post(id) | MenuKind::Comment(id, ..) | MenuKind::Links(id, _)) => Some(store::split_thread_key(id).0),
        _ => None,
    }
}

impl Mounter<RdHost> for Mount {
    fn mount(
        &mut self,
        inst: InstanceId,
        arg: &RdArg,
        _ret: &ReturnState<u32, ()>,
        cx: &Cx<'_, RdHost>,
        _fx: &mut Effects<'_, RdHost>,
    ) -> Box<dyn Screen<RdHost>> {
        let entry = match cx.owner {
            InputOwner::Entry(e) => e,
            _ => EntryId(0),
        };
        if let Some(id) = post_of(arg) {
            self.open.push((inst, id.to_string()));
        }
        use screens::*;
        match arg {
            RdArg::Home => Box::new(feed::FeedScreen::home(entry, cx)),
            RdArg::Feed(f) => Box::new(feed::FeedScreen::new(entry, f.clone(), cx)),
            RdArg::Post { id, comment } => Box::new(post::PostScreen::new(entry, id.clone(), comment.clone())),
            RdArg::Viewer { id, index } => Box::new(viewer::ViewerScreen::new(entry, id.clone(), *index)),
            RdArg::Pictures { post, title, items } => Box::new(viewer::ViewerScreen::pictures(entry, post.clone(), title.clone(), items.clone())),
            RdArg::Link { url, post } if crate::web::openable(url) && cx.views.store.prefs.get("web_links") == "page" && crate::web::available() => {
                Box::new(web::WebScreen::new(entry, url.clone(), post.clone().filter(|p| !p.is_empty())))
            }
            RdArg::Link { url, post } | RdArg::Reader { url, post } if rd_core::article::readable(url) => Box::new(reader::ReaderScreen::new(entry, url.clone(), post.clone())),
            RdArg::Link { url, .. } | RdArg::Reader { url, .. } => Box::new(viewer::LinkScreen::new(entry, url.clone())),
            RdArg::Settings => Box::new(settings::SettingsScreen::root(entry)),
            RdArg::SettingsPage(i) => Box::new(settings::SettingsScreen::page(entry, *i)),
            RdArg::Lists => Box::new(settings::ListsScreen::new(entry)),
            RdArg::About => Box::new(settings::SettingsScreen::about(entry)),
            RdArg::ApiSettings => Box::new(api::ApiScreen::new(entry)),
            RdArg::Type(t) => {
                let current = match t {
                    Typing::Api(f) => cx.views.store.draft.get(*f).to_string(),
                    Typing::ImgurId => cx.views.store.prefs.imgur_client_id.clone().unwrap_or_default(),
                    Typing::Reply { parent, .. } => cx.views.store.draft_for(parent).unwrap_or_default().to_string(),
                    Typing::IdleSub => cx.views.store.prefs.idle_sub.clone().unwrap_or_default(),
                    Typing::DeviceName(key) => cx.views.store.sync.devices.iter().find(|d| d.key == *key).map(|d| d.name.clone()).unwrap_or_default(),
                    Typing::SyncServer => crate::sync::server(&cx.views.store.prefs).unwrap_or_default(),
                    _ => String::new(),
                };
                Box::new(keyboard::KeyboardScreen::new(entry, t.clone(), &current, cx))
            }
            RdArg::Subs => Box::new(subs::SubsScreen::new(entry)),
            RdArg::SignIn => Box::new(signin::SignInScreen::new(entry)),
            RdArg::Inbox => Box::new(subs::InboxScreen::new(entry)),
            RdArg::Menu(k) => Box::new(menu::MenuScreen::new(entry, k.clone(), cx)),
            RdArg::Play { url, title, looping } => Box::new(player::PlayerScreen::new(entry, url.clone(), title.clone(), *looping)),
            RdArg::PostComments { id } => Box::new(post::PostScreen::new(entry, id.clone(), None).to_comments()),
            RdArg::Accounts => Box::new(settings::SettingsScreen::accounts(entry)),
            RdArg::Sync => Box::new(sync::SyncScreen::new(entry)),
            RdArg::Devices => Box::new(devices::DevicesScreen::new(entry, None)),
            RdArg::Device(key) => Box::new(devices::DevicesScreen::new(entry, Some(*key))),
            RdArg::Sheet => Box::new(sheet::SheetScreen::new(entry)),
            RdArg::Earlier => Box::new(earlier::EarlierScreen::new(entry, None)),
            RdArg::EarlierAt(point) => Box::new(earlier::EarlierScreen::new(entry, Some(*point))),
            RdArg::Message(name) => Box::new(subs::MessageScreen::new(entry, name.clone())),
            RdArg::SubInfo { sub, from_feed } => Box::new(subinfo::SubInfoScreen::new(entry, sub.clone(), *from_feed)),
            RdArg::Profile(name) => Box::new(profile::ProfileScreen::new(entry, name.clone())),
            RdArg::CustomFeeds => Box::new(subs::SubsScreen::custom_feeds(entry)),
            RdArg::Slideshow { key, start, mode } => Box::new(slideshow::SlideshowScreen::new(entry, key.clone(), start.clone(), *mode)),
        }
    }
}

/// Results workers post back to the main thread.
enum Work {
    Removed(crate::devices::Key, Result<(), String>),
    Sheet(Result<crate::sync::Sheet, String>),
    Earlier(Result<Vec<crate::earlier::Earlier>, String>),
    Feed { epoch: u64, key: FeedKey, more: bool, result: Result<(Vec<Post>, Option<String>), rd_core::RdError> },
    /// A thread (by key) arrived: a preview's `partial` one, or a whole one to `merge` over the
    /// copy on screen.
    Thread { epoch: u64, id: String, sort: CommentSort, partial: bool, merge: bool, result: Result<(Post, Vec<Node>), String> },
    More { epoch: u64, post: String, more_id: String, result: Result<(Vec<Node>, Vec<String>), String> },
    Imgur { id: String, media: Option<Media> },
    About { epoch: u64, sub: String, result: Result<SubAbout, String> },
    Multis { epoch: u64, result: Result<Vec<model::Multi>, String> },
    SubInfo { epoch: u64, sub: String, result: Result<(model::SubInfo, Vec<model::Rule>), String> },
    Profile { epoch: u64, name: String, result: Result<model::UserInfo, String> },
    UserItems { epoch: u64, key: FeedKey, more: bool, result: Result<(Vec<comments::Thing>, Option<String>), String> },
    Subs { epoch: u64, mine: bool, query: Option<String>, result: Result<Vec<Subreddit>, String> },
    /// An action went through, or failed with this message.
    Action { settle: Option<Settle>, error: Option<String>, ok_toast: Option<String> },
    Replied { parent: String, post: String, result: Result<Option<Node>, String> },
    Article { url: String, result: Result<rd_core::article::Article, String> },
    /// `/api/v1/me`; `asked` is the unread-count generation it was asked in (`None`: it failed).
    Me { epoch: u64, asked: u32, name: Option<String>, unread: Option<i64> },
    Inbox { epoch: u64, result: Result<Vec<Message>, String> },
    /// One message arrived; from whom, when known.
    NewMessage { epoch: u64, from: Option<String> },
    SignedIn { result: Result<Saved, String> },
    /// The session's token changed: keep it.
    Saved { epoch: u64, saved: Saved },
    /// Open this page (a share link was resolved).
    Navigate(Option<RdArg>),
}

pub struct AppRig {
    /// The interface language last applied (the "language" option); empty before the first frame.
    applied_language: String,
    mounter: Mount,
    pub store: Store,
    pub now_ms: u32,
    measure: plx_gfx::text::TtfMeasure,
    next_req: u32,
    done: Arc<Mutex<Vec<(Addr, Work)>>>,
    /// Bumped when the API settings or the account change: results of an older session are dropped.
    epoch: u64,
    session: Option<Arc<Session>>,
    phone: Option<rd_phone::PhoneForm>,
    /// The machine that opened the phone form (gets `Changed` when it delivers).
    phone_from: Option<MachineId>,
    /// The sign-in flow's phone page and the nonce it expects.
    signin_phone: Option<rd_phone::PhoneForm>,
    signin_nonce: String,
    /// Reddit's approve page for the running sign-in.
    signin_authorize: String,
    /// The sign-in was opened in the TV's browser: close it and come back when it is done.
    signin_browser: bool,
    /// The Sign in screen: it hears when the sign-in ends (and closes once signed in).
    signin_from: Option<MachineId>,
    /// The keyboard's "Type on phone" page.
    type_phone: Option<rd_phone::PhoneForm>,
    /// Notifications made on the main thread, delivered with the next frame.
    pending: Vec<(Addr, RdMsg)>,
    /// Every screen that asked for something gets `Changed` when anything arrives.
    listeners: Vec<MachineId>,
    read_dirty: bool,
    read_saved_ms: u32,
    /// The posts left after the last eviction.
    kept_after_evict: usize,
    seen_dirty: bool,
    seen_saved_ms: u32,
    player: crate::player::Player,
    /// The app is on screen (the frame loop sets it): news is a toast, else the TV's notification.
    pub foreground: bool,
    /// The unread count: when it was last asked, whether an answer is out, whether the count is
    /// known yet (only growth after that is news), and its generation (bumped when messages are
    /// marked read here, so an answer asked before that is not taken).
    me_at: u32,
    me_busy: bool,
    unread_known: bool,
    unread_gen: u32,
    /// The sharing with other devices.
    sync: crate::sync::Sync,
}

impl AppRig {
    pub fn new() -> Self {
        let mut store = Store::new();
        let sync = crate::sync::Sync::at_start(&mut store);
        let mut rig = AppRig {
            mounter: Mount::default(),
            store,
            sync,
            now_ms: 0,
            measure: plx_gfx::text::TtfMeasure,
            next_req: 0,
            done: Default::default(),
            epoch: 0,
            session: None,
            phone: None,
            phone_from: None,
            signin_phone: None,
            signin_nonce: String::new(),
            applied_language: String::new(),
            signin_authorize: String::new(),
            signin_browser: false,
            signin_from: None,
            type_phone: None,
            pending: Vec::new(),
            listeners: Vec::new(),
            read_dirty: false,
            read_saved_ms: 0,
            kept_after_evict: 0,
            seen_dirty: false,
            seen_saved_ms: 0,
            player: crate::player::Player::new(),
            foreground: true,
            me_at: 0,
            me_busy: false,
            unread_known: false,
            unread_gen: 0,
        };
        rig.apply_prefs();
        if rig.store.signed_in() {
            rig.refresh_me();
        }
        rig
    }

    fn apply_prefs(&self) {
        let p = &self.store.prefs;
        p.apply();
        crate::flow::SMOOTH.store(p.on("smooth_scroll"), std::sync::atomic::Ordering::Relaxed);
        crate::EDGE_SPEED.store(
            match p.get("edge_scroll") {
                "off" => 0,
                "slow" => 3,
                "fast" => 12,
                _ => 6,
            },
            std::sync::atomic::Ordering::Relaxed,
        );
        crate::WHEEL_ROWS.store(p.num("wheel_rows").clamp(1, 3) as u8, std::sync::atomic::Ordering::Relaxed);
        screens::common::KEY_HINTS.store(p.on("key_hints"), std::sync::atomic::Ordering::Relaxed);
    }

    /// The app came back from the background: the unread count is fetched again, and screens
    /// see `resume_gen` move and refresh what went stale.
    pub fn on_foreground(&mut self) {
        self.store.resume_gen = self.store.resume_gen.wrapping_add(1);
        self.refresh_me();
        self.sync.set_visible(true);
        self.store.bump();
        plx_machine::present::wake_from_worker();
    }

    /// Another app is on screen: nothing waits for news from other devices.
    pub fn on_background(&mut self) {
        self.sync.set_visible(false);
        self.flush();
    }

    pub fn on_exit(&mut self) {
        self.flush();
        self.sync.forget();
    }

    /// Writes what is kept on a timer now (the read posts, the visits for the new comments): the
    /// app is leaving or may be closed.
    pub fn flush(&mut self) {
        if self.read_dirty {
            self.read_dirty = false;
            self.read_saved_ms = self.now_ms;
            store::store_read(&self.store.read);
            self.sync.put_opened();
        }
        if self.seen_dirty {
            self.seen_dirty = false;
            self.seen_saved_ms = self.now_ms;
            crate::seen::save(&self.store.seen);
            self.sync.put_opened();
        }
    }

    /// Pages the dispatcher unmounted: their posts may be dropped from the store again.
    pub fn unmounted(&mut self, gone: &[InstanceId]) {
        self.mounter.open.retain(|(i, _)| !gone.contains(i));
    }

    /// Drops posts and threads nothing shows once the store is large. When the posts that stay
    /// still fill it (pages need them), it waits for a few hundred more before trying again.
    fn evict(&mut self) {
        if self.store.posts.len() > store::POSTS_MAX.max(self.kept_after_evict + 500) {
            let open: HashSet<String> = self.mounter.open.iter().map(|(_, id)| id.clone()).collect();
            self.store.evict(&open, self.now_ms);
            self.kept_after_evict = self.store.posts.len();
        }
    }

    fn next_addr(&mut self, to: MachineId) -> Addr {
        self.next_req += 1;
        Addr { to, req: RequestId(self.next_req) }
    }

    fn listen(&mut self, m: MachineId) {
        if !self.listeners.contains(&m) {
            self.listeners.push(m);
            if self.listeners.len() > 32 {
                self.listeners.remove(0);
            }
        }
    }

    fn spawn(&mut self, from: MachineId, name: &'static str, job: impl FnOnce() -> Work + Send + 'static) {
        self.listen(from);
        let addr = self.next_addr(from);
        let done = self.done.clone();
        let spawned = plx_base::task::spawn(name, move || {
            let r = job();
            done.lock().unwrap().push((addr, r));
            plx_machine::present::wake_from_worker();
        });
        if spawned.is_none() {
            crate::log(&format!("{name}: could not start worker thread"));
        }
    }

    /// The Reddit session of the saved settings (made once, shared by every request).
    fn session(&mut self) -> Option<Arc<Session>> {
        if self.session.is_none() {
            let saved = self.store.saved.as_ref()?;
            let s = Session::from_saved(rd_core::session::http_client(), saved, rd_core::ua::host_platform())?;
            self.session = Some(Arc::new(s));
        }
        self.session.clone()
    }

    fn reset_session(&mut self) {
        self.session = None;
        self.epoch += 1;
        self.store.feeds.clear();
        self.store.threads.clear();
        self.store.about.clear();
        self.store.subs_mine = Default::default();
        self.store.flights = Default::default();
        self.store.multis = Default::default();
        self.store.sub_pages.clear();
        self.store.profiles.clear();
        self.store.user_pages.clear();
        self.store.bump();
    }

    fn notify_all(&mut self) {
        for m in self.listeners.clone() {
            let a = self.next_addr(m);
            self.pending.push((a, RdMsg::Changed));
        }
    }

    /// Main thread, once per frame: poll the phone forms, move finished worker results into the
    /// store, and return the notifications for the screens that asked.
    pub fn drain(&mut self, now_ms: u32) -> Vec<(Addr, RdMsg)> {
        self.now_ms = now_ms;
        // The translations in strings.tsv: the chosen language, or the TV's ("system").
        let lang = self.store.prefs.get("language");
        if lang != self.applied_language {
            self.applied_language = lang.to_string();
            crate::i18n::set_language(lang, plx_platform::i18n::current().format_locale());
            crate::log(&format!("language: {lang} -> {}", crate::i18n::current()));
            self.store.bump();
        }
        if self.store.toast.as_ref().is_some_and(|(_, until)| now_ms.wrapping_sub(*until) < u32::MAX / 2) {
            self.store.toast = None;
            plx_machine::present::wake_from_worker();
        }
        if self.store.hidden.as_ref().is_some_and(|h| now_ms.wrapping_sub(h.until_ms) < u32::MAX / 2) {
            self.store.hidden = None;
        }
        self.poll_phone();
        self.poll_signin_phone();
        self.poll_type_phone();
        self.poll_sync();
        if self.player.active() {
            self.player.tick();
            let notice = self.player.status.lock().unwrap().notice.take();
            if let Some(m) = notice {
                self.store.toast(m, now_ms);
            }
            let st = self.player.status.lock().unwrap().clone();
            if st.position_ms != self.store.play.position_ms || st.phase != self.store.play.phase {
                plx_machine::present::wake_from_worker();
            }
            self.store.play = st;
        }
        if self.read_dirty && now_ms.wrapping_sub(self.read_saved_ms) > 10_000 {
            self.read_dirty = false;
            self.read_saved_ms = now_ms;
            store::store_read(&self.store.read);
            self.sync.put_opened();
        }
        if self.seen_dirty && now_ms.wrapping_sub(self.seen_saved_ms) > 10_000 {
            self.seen_dirty = false;
            self.seen_saved_ms = now_ms;
            crate::seen::save(&self.store.seen);
            self.sync.put_opened();
        }
        if let Some(why) = self.session.as_ref().and_then(|s| s.take_auth_lost()) {
            self.sign_in_lost(why);
        }
        if self.store.signed_in() && !self.me_busy && now_ms.wrapping_sub(self.me_at) >= crate::inbox::POLL_MS {
            self.refresh_me();
        }
        let mut out = std::mem::take(&mut self.pending);
        let done = std::mem::take(&mut *self.done.lock().unwrap());
        let any = !done.is_empty();
        for (addr, w) in done {
            self.take(w);
            out.push((addr, RdMsg::Changed));
        }
        if any {
            self.store.bump();
            // Everyone listening redraws (a vote shows on the feed and the post at once).
            for m in self.listeners.clone() {
                if !out.iter().any(|(a, _)| a.to == m) {
                    let a = self.next_addr(m);
                    out.push((a, RdMsg::Changed));
                }
            }
        }
        out
    }

    fn poll_sync(&mut self) {
        if let Some(e) = self.sync.take_failed() {
            self.store.toast(format!("{}: {e}", crate::i18n::tr("Something went wrong")), self.now_ms);
        }
        let (view, news, error) = self.sync.poll(&mut self.store);
        if let Some(e) = error {
            self.store.toast(format!("{} {e}", crate::i18n::tr("This could not be saved:")), self.now_ms);
        }
        let Some(view) = view else { return };
        self.store.sync = view;
        if news.prefs {
            self.apply_prefs();
        }
        if news.prefs || news.posts {
            // The feeds show stars, and which posts were read.
            for f in self.store.feeds.values_mut() {
                f.gen = f.gen.wrapping_add(1);
            }
        }
        if news.identity {
            self.store.draft = store::Draft::from_saved(self.store.saved.as_ref());
            // Votes and saves on the posts are the previous account's.
            self.store.posts.clear();
            self.account_changed();
        }
        self.store.bump();
        self.notify_all();
    }

    fn take(&mut self, w: Work) {
        let now = self.now_ms;
        match w {
            Work::Removed(key, result) => {
                self.store.removing = None;
                if let Err(e) = &result {
                    crate::log(&format!("sync: removing a device: {e}"));
                }
                self.store.not_removed = result.err().map(|e| (key, e));
                self.sync.look_again();
            }
            Work::Sheet(result) => {
                self.store.sheet = match result {
                    Ok(sheet) => crate::sync::Making::Made(sheet),
                    Err(e) => {
                        crate::log(&format!("recovery sheet: {e}"));
                        crate::sync::Making::Failed(e)
                    }
                };
                self.sync.look_again();
            }
            Work::Earlier(result) => {
                if let Err(e) = &result {
                    crate::log(&format!("earlier versions: {e}"));
                    self.store.toast(format!("{}: {e}", crate::i18n::tr("Something went wrong")), now);
                }
                self.store.earlier = Some(result.unwrap_or_default());
            }
            Work::Feed { epoch, key, more, result } => {
                if epoch != self.epoch {
                    return;
                }
                // A post kept when it was opened is older than one that is here.
                let kept = key.feed == Feed::History;
                let st = self.store.feeds.entry(key).or_default();
                st.loading = false;
                st.reloading = false;
                st.gen = st.gen.wrapping_add(1);
                let had = !st.ids.is_empty();
                let mut failed = None;
                match result {
                    Ok((posts, after)) => {
                        st.error = None;
                        st.auth_failed = false;
                        st.retry = None;
                        if !more {
                            st.ids.clear();
                            st.fetched_at = rd_core::now_secs();
                        }
                        // Reddit's stand-in for a withheld NSFW subreddit is not a post to show.
                        let sent = posts.len();
                        let posts: Vec<_> = posts.into_iter().filter(|p| !rd_core::model::is_mature_gate(p)).collect();
                        if !more {
                            st.gated = sent > 0 && posts.is_empty();
                        }
                        st.done = after.is_none() || posts.is_empty();
                        st.after = after;
                        let mut seen: HashSet<String> = st.ids.iter().cloned().collect();
                        let mut new_items = Vec::new();
                        for p in posts {
                            if seen.insert(p.id.clone()) {
                                st.ids.push(p.id.clone());
                                new_items.push(p);
                            }
                        }
                        for p in new_items {
                            let id = p.id.clone();
                            if kept && self.store.posts.contains_key(&id) {
                                continue;
                            }
                            let item = PostItem::new(p);
                            // A post resolved before (Imgur) keeps its resolved media.
                            let keep = self.store.posts.get(&id).filter(|old| !matches!(old.media, Media::Imgur(_))).map(|o| o.media.clone());
                            let mut item = item;
                            if let (Some(m), Media::Imgur(_)) = (keep, &item.media) {
                                item.media = m;
                            }
                            item.new_comments = self.store.seen.grown(&id, item.post.num_comments);
                            self.store.posts.insert(id, item);
                        }
                    }
                    Err(e) => {
                        let text = crate::errors::plain(&e);
                        st.auth_failed = matches!(e, rd_core::RdError::InvalidGrant | rd_core::RdError::Unauthorized);
                        st.retry = match e {
                            rd_core::RdError::RateLimited { reset_secs } => Some((reset_secs, more)),
                            _ => None,
                        };
                        // With posts on screen the error is not drawn where the user looks.
                        if had {
                            failed = Some(format!("{}: {text}", crate::i18n::tr(if more { "Couldn't load more posts" } else { "Couldn't refresh" })));
                        }
                        st.error = Some(text);
                    }
                }
                if let Some(t) = failed {
                    self.store.toast(t, now);
                }
                self.resolve_visible_imgur();
                self.evict();
            }
            Work::Thread { epoch, id, sort, partial, merge, result } => {
                if epoch != self.epoch {
                    return;
                }
                let st = self.store.threads.entry(id.clone()).or_insert_with(|| new_thread(sort));
                // A preview's light load that a full one overtook.
                if partial && !st.partial {
                    return;
                }
                st.loading = false;
                st.gen = st.gen.wrapping_add(1);
                let mut failed = None;
                match result {
                    Ok((post, tree)) => {
                        st.error = None;
                        st.sort = sort;
                        st.partial = partial;
                        let prev = st.fetched_at as i64;
                        st.fetched_at = rd_core::now_secs();
                        let auto = auto_collapsed(&tree, &self.store.prefs);
                        if merge {
                            let before = comments::comment_names(&st.tree);
                            st.tree = comments::merge_fresh(std::mem::take(&mut st.tree), tree);
                            // News are comments written since the last load: an older one that sat
                            // behind a "load more" row (or past the listing's cut) and now shows
                            // inline is not. The slack allows for the TV's clock and Reddit's cache.
                            let fresh = comments::comments_since(&st.tree, prev - ARRIVED_SLACK_SECS);
                            st.arrived.extend(fresh.into_iter().filter(|n| !before.contains(n)));
                            // What the user opened or closed stays so; deep replies and moderator
                            // notes that just came start collapsed like the rest.
                            st.toggled.extend(auto.into_iter().filter(|n| !before.contains(n)));
                        } else {
                            st.tree = tree;
                            st.toggled = auto;
                            // A comment's thread shows that comment, whatever starts collapsed.
                            if let (_, Some(c)) = store::split_thread_key(&id) {
                                open_path(&st.tree, &format!("t1_{c}"), &mut st.toggled);
                            }
                        }
                        let id = store::split_thread_key(&id).0.to_string();
                        let old_media = self.store.posts.get(&id).map(|o| o.media.clone());
                        let mut item = PostItem::new(post);
                        if let (Some(m), Media::Imgur(_)) = (old_media, &item.media) {
                            if !matches!(m, Media::Imgur(_)) {
                                item.media = m;
                            }
                        }
                        item.new_comments = self.store.seen.grown(&id, item.post.num_comments);
                        let imgur = matches!(item.media, Media::Imgur(_));
                        self.store.posts.insert(id.clone(), item);
                        if imgur {
                            self.resolve_imgur(MachineId::Nav, &id);
                        }
                    }
                    Err(e) => {
                        crate::log(&format!("thread {id}: {e}"));
                        // A full load over a preview (or in another sort) failed: the comments on
                        // screen are not the whole thread, and the page draws errors only over an
                        // empty list.
                        if !partial && !merge && !st.tree.is_empty() {
                            failed = Some(format!("{}: {e}", crate::i18n::tr("Couldn't load comments")));
                        }
                        st.error = Some(e);
                    }
                }
                if let Some(t) = failed {
                    self.store.toast(t, now);
                }
            }
            Work::More { epoch, post, more_id, result } => {
                if epoch != self.epoch {
                    return;
                }
                if let Some(st) = self.store.threads.get_mut(&post) {
                    st.loading_more.remove(&more_id);
                    st.gen = st.gen.wrapping_add(1);
                    match result {
                        Ok((things, remaining)) => {
                            comments::splice_more(&mut st.tree, &more_id, things, remaining);
                        }
                        Err(e) => self.store.toast(format!("Couldn't load more comments: {e}"), now),
                    }
                }
            }
            Work::Article { url, result } => {
                let state = match result {
                    Ok(a) => store::ArticleState::Ready(Arc::new(a)),
                    Err(e) => {
                        crate::log(&format!("reader {}: {e}", media::host(&url)));
                        store::ArticleState::Failed
                    }
                };
                self.store.set_article(url, state);
            }
            Work::Imgur { id, media } => {
                self.store.imgur_pending.remove(&id);
                if let (Some(m), Some(p)) = (media, self.store.posts.get_mut(&id)) {
                    p.media = m;
                }
                for f in self.store.feeds.values_mut() {
                    if f.ids.contains(&id) {
                        f.gen = f.gen.wrapping_add(1);
                    }
                }
            }
            Work::About { epoch, sub, result } => match result {
                // Asked for under the previous account: its "joined" is not this one's.
                _ if epoch != self.epoch => {}
                Ok(a) => {
                    self.store.about.insert(sub.to_ascii_lowercase(), a);
                }
                Err(e) => crate::log(&format!("about r/{sub}: {e}")),
            },
            Work::Multis { epoch, result } => {
                if epoch != self.epoch {
                    return;
                }
                let list = &mut self.store.multis;
                list.loading = false;
                list.gen = list.gen.wrapping_add(1);
                match result {
                    Ok(mut items) => {
                        items.sort_by_key(|m| m.display_name.to_lowercase());
                        list.items = items;
                        list.error = None;
                    }
                    Err(e) => {
                        let shown = !list.items.is_empty();
                        list.error = Some(e.clone());
                        if shown {
                            self.store.toast(crate::i18n::tr("Couldn't refresh: {}").replace("{}", &e), now);
                        }
                    }
                }
            }
            Work::SubInfo { epoch, sub, result } => {
                if epoch != self.epoch {
                    return;
                }
                let key = sub.to_ascii_lowercase();
                let page = self.store.sub_pages.entry(key.clone()).or_default();
                page.loading = false;
                page.gen = page.gen.wrapping_add(1);
                match result {
                    Ok((info, rules)) => {
                        // The feed's header and Join button read the same numbers.
                        self.store.about.insert(key, SubAbout { sub: info.sub.clone(), subscribed: info.subscribed, active: info.active });
                        page.info = Some(info);
                        page.rules = rules;
                        page.error = None;
                    }
                    Err(e) => {
                        // A page already shown stays; only a first load shows the error in it.
                        let shown = page.info.is_some();
                        page.error = Some(e.clone());
                        if shown {
                            self.store.toast(crate::i18n::tr("Couldn't refresh: {}").replace("{}", &e), now);
                        }
                    }
                }
            }
            Work::Profile { epoch, name, result } => {
                if epoch != self.epoch {
                    return;
                }
                let p = self.store.profiles.entry(name.to_ascii_lowercase()).or_default();
                p.loading = false;
                match result {
                    Ok(info) => {
                        p.info = Some(info);
                        p.error = None;
                    }
                    Err(e) => {
                        let shown = p.info.is_some();
                        p.error = Some(e.clone());
                        if shown {
                            self.store.toast(crate::i18n::tr("Couldn't refresh: {}").replace("{}", &e), now);
                        }
                    }
                }
            }
            Work::UserItems { epoch, key, more, result } => {
                if epoch != self.epoch {
                    return;
                }
                // Posts join every other post (a vote shows everywhere); the page lists them by ID.
                let result = result.map(|(things, after)| {
                    let items: Vec<store::UserItem> = things
                        .into_iter()
                        .map(|t| match t {
                            comments::Thing::Post(p) => {
                                let id = p.id.clone();
                                self.keep_post(p);
                                store::UserItem::Post(id)
                            }
                            comments::Thing::Comment(c) => store::UserItem::Comment(Box::new(c)),
                        })
                        .collect();
                    (items, after)
                });
                let page = self.store.user_pages.entry(key).or_default();
                page.loading = false;
                page.gen = page.gen.wrapping_add(1);
                match result {
                    Ok((items, after)) => page.take(items, after, more),
                    Err(e) => {
                        page.error = Some(e);
                        page.error_more = more;
                    }
                }
            }
            Work::Subs { epoch, mine, query, result } => {
                // The previous account's subscriptions (the session reset already emptied the list).
                if mine && query.is_none() && epoch != self.epoch {
                    return;
                }
                let list = match (&query, mine) {
                    (Some(q), _) => {
                        if self.store.subs_search.0 != *q {
                            return;
                        }
                        &mut self.store.subs_search.1
                    }
                    (None, true) => &mut self.store.subs_mine,
                    (None, false) => &mut self.store.subs_popular,
                };
                list.loading = false;
                list.gen = list.gen.wrapping_add(1);
                match result {
                    Ok(mut items) => {
                        if mine {
                            items.sort_by_key(|s| s.display_name.to_ascii_lowercase());
                        }
                        list.items = items;
                        list.error = None;
                    }
                    Err(e) => list.error = Some(e),
                }
            }
            Work::Action { settle, error, ok_toast } => {
                if let Some(f) = settle {
                    f(&mut self.store, error.is_none());
                }
                if let Some(e) = error {
                    self.store.toast(e, now);
                } else if let Some(t) = ok_toast {
                    self.store.toast(t, now);
                }
            }
            Work::Replied { parent, post, result } => match result {
                Ok(node) => {
                    self.store.drafts.remove(&parent);
                    // Into the post's whole thread and any comment's thread open on it.
                    if let Some(node) = node {
                        let post = store::split_thread_key(&post).0;
                        for (k, st) in self.store.threads.iter_mut().filter(|(k, _)| store::split_thread_key(k).0 == post) {
                            if insert_reply(&mut st.tree, node.clone(), k == post) {
                                st.gen = st.gen.wrapping_add(1);
                            }
                        }
                    }
                    self.store.toast("Reply sent", now);
                }
                // The draft stays: Reply on the same comment brings the text back.
                Err(e) => self.store.toast(crate::i18n::tr("Couldn't send the reply: {}. Your text is kept.").replace("{}", e.trim_end_matches('.')), now),
            },
            Work::Me { epoch, asked, name, unread } => {
                self.me_busy = false;
                if epoch != self.epoch {
                    return;
                }
                if let Some(n) = unread.filter(|_| asked == self.unread_gen) {
                    let grew = crate::inbox::grew(self.unread_known.then_some(self.store.unread), n);
                    self.store.unread = n;
                    self.unread_known = true;
                    if let Some(more) = grew {
                        self.announce(more);
                    }
                }
                if let (Some(n), Some(s)) = (name, self.store.saved.as_mut()) {
                    if s.username.as_deref() != Some(&n) {
                        s.username = Some(n);
                        let _ = store::store_saved(s);
                    }
                }
            }
            Work::Inbox { epoch, result } => {
                // The previous account's (the new one's own load may be on its way).
                if epoch != self.epoch {
                    return;
                }
                self.store.inbox.loading = false;
                self.store.inbox.gen = self.store.inbox.gen.wrapping_add(1);
                match result {
                    Ok(m) => {
                        // What is shown is read now (the bars stay for this visit).
                        let unread: Vec<String> = m.iter().filter(|m| m.unread).map(|m| m.name.clone()).collect();
                        self.store.messages = m;
                        self.store.inbox.error = None;
                        if !unread.is_empty() {
                            // Counts asked before this are stale, and the next one only sets the
                            // mark (a mark that did not go through is no news).
                            self.store.unread = (self.store.unread - unread.len() as i64).max(0);
                            self.unread_gen = self.unread_gen.wrapping_add(1);
                            self.unread_known = false;
                            self.action(MachineId::Nav, listing::mark_read(&unread), None, None);
                        }
                    }
                    Err(e) => self.store.inbox.error = Some(e),
                }
            }
            Work::NewMessage { epoch, from } => {
                if epoch == self.epoch {
                    self.tell(crate::inbox::alert(1, from.as_deref()));
                }
            }
            Work::SignedIn { result } => {
                if let Some(v) = self.store.signin.as_mut() {
                    v.busy = false;
                }
                match result {
                    Ok(saved) => {
                        let name = saved.username.clone().unwrap_or_default();
                        if let Err(e) = store::store_saved(&saved) {
                            self.store.toast(format!("Couldn't save the account: {e}"), now);
                            return;
                        }
                        // An account added while another was in use: both stay on the TV.
                        if let Some(cur) = self.store.saved.take().filter(|c| c.refresh_token.is_some()) {
                            crate::accounts::upsert(&mut self.store.accounts, cur);
                        }
                        crate::accounts::upsert(&mut self.store.accounts, saved.clone());
                        crate::accounts::store(&self.store.accounts);
                        self.store.saved = Some(saved);
                        self.store.signins = self.store.signins.wrapping_add(1);
                        self.store.signin_lost = false;
                        self.signin_stop();
                        self.account_changed();
                        self.store.toast(format!("Signed in as u/{name}"), now);
                    }
                    Err(e) => {
                        // A code works once: start a fresh sign-in (new page and address) and
                        // keep the reason on screen.
                        if self.store.signin.is_some() {
                            self.signin_start();
                        }
                        if let Some(v) = self.store.signin.as_mut() {
                            v.error = Some(e);
                        }
                    }
                }
            }
            Work::Navigate(arg) => match arg {
                Some(a) => self.store.nav_request = Some(a),
                None => self.store.toast("Couldn't open that share link", now),
            },
            Work::Saved { epoch, saved: s } => {
                // Only the same account's newer token: a late one must not undo a sign-out or a switch.
                let same = |old: &Saved| old.client_id == s.client_id && old.refresh_token == s.refresh_token;
                if epoch == self.epoch && self.store.saved.as_ref().is_some_and(|old| same(old) && old.access_token != s.access_token) {
                    let _ = store::store_saved(&s);
                    self.store.saved = Some(s);
                }
            }
        }
    }

    /// The phone form: is it still open, was it opened, did it deliver?
    fn poll_phone(&mut self) {
        let Some(p) = &self.phone else { return };
        if let Some(values) = p.take() {
            let get = |k: &str| values.get(k).cloned().unwrap_or_default();
            for f in Field::ALL {
                self.store.draft.set(f, get(f.key()));
            }
            self.close_phone();
            if crate::accounts::new_client_signs_out(&self.store) {
                // Not without asking: the page's Save asks first.
                self.store.toast("A new client ID signs out every account: choose Save and connect to go ahead", self.now_ms);
            } else {
                // The page validated with the same rules, so this saves.
                self.save_api(true);
            }
            self.notify_phone_owner();
            return;
        }
        let opened = p.opened();
        if !p.running() {
            self.close_phone();
            self.store.toast("The phone link expired", self.now_ms);
            self.notify_phone_owner();
        } else if let Some(v) = &mut self.store.phone {
            if v.opened != opened {
                v.opened = opened;
                self.notify_phone_owner();
            }
        }
    }

    fn notify_signin_screen(&mut self) {
        if let Some(m) = self.signin_from {
            let a = self.next_addr(m);
            self.pending.push((a, RdMsg::Changed));
        }
    }

    fn notify_phone_owner(&mut self) {
        if let Some(m) = self.phone_from {
            let a = self.next_addr(m);
            self.pending.push((a, RdMsg::Changed));
        }
    }

    fn close_phone(&mut self) {
        self.phone = None;
        self.store.phone = None;
    }

    fn open_phone(&mut self) {
        let mut form = rd_phone::Form::new("rdtnative: Reddit API settings");
        form.intro = config::SETUP_STEPS.iter().map(|s| s.to_string()).collect();
        for f in Field::ALL {
            let s = f.spec(&self.store.draft);
            form.fields.push(
                rd_phone::Field::new(s.key, s.label)
                    .value(&s.value)
                    .placeholder(&s.placeholder)
                    .help(s.help)
                    .kind(if s.url { rd_phone::Kind::Url } else { rd_phone::Kind::Text })
                    .max_len(s.max_len),
            );
        }
        let validate = |v: &rd_phone::Values| {
            config::from_values(|k| v.get(k).cloned().unwrap_or_default())
                .map(|_| ())
                .map_err(|e| e.into_iter().map(|e| (e.field.to_string(), e.message)).collect())
        };
        match rd_phone::PhoneForm::start(form, Box::new(validate)) {
            Ok(p) => {
                crate::log("phone form: open");
                self.store.phone = Some(PhoneView { url: p.url.clone(), opened: false });
                self.phone = Some(p);
            }
            Err(e) => self.store.toast(format!("Couldn't open the phone link: {e}"), self.now_ms),
        }
    }

    /// The keyboard's "Type on phone": a one-time page with one field holding the text so far,
    /// checked by the keyboard's own rules. What it sends goes to the keyboard as `incoming`.
    fn open_type_phone(&mut self, target: Typing, text: String) {
        self.close_type_phone();
        let form = screens::keyboard::phone_form(&target, &text, &self.store);
        let rules = target.clone();
        let validate = move |v: &rd_phone::Values| {
            screens::keyboard::check(&rules, v.get("text").map_or("", String::as_str)).map_err(|e| vec![("text".to_string(), e)])
        };
        match rd_phone::PhoneForm::start(form, Box::new(validate)) {
            Ok(p) => {
                crate::log("type on phone: open");
                self.store.type_phone = Some(TypePhoneView { url: p.url.clone(), opened: false, target });
                self.type_phone = Some(p);
            }
            Err(e) => self.store.toast(crate::i18n::tr("Couldn't open the phone link: {}").replace("{}", &e), self.now_ms),
        }
    }

    fn close_type_phone(&mut self) {
        self.type_phone = None;
        self.store.type_phone = None;
    }

    /// The keyboard's phone page: sent (the text goes to the keyboard), expired, or opened.
    fn poll_type_phone(&mut self) {
        let Some(p) = &self.type_phone else { return };
        if let Some(values) = p.take() {
            self.close_type_phone();
            let text = values.get("text").cloned().unwrap_or_default();
            self.store.incoming = Incoming { seq: self.store.incoming.seq.wrapping_add(1), text, done: true };
        } else if !p.running() {
            self.close_type_phone();
            self.store.toast("The phone link expired", self.now_ms);
        } else {
            let opened = p.opened();
            match &mut self.store.type_phone {
                Some(v) if v.opened != opened => v.opened = opened,
                _ => return,
            }
        }
        self.store.bump();
        plx_machine::present::wake_from_worker();
    }

    /// Words said to the TV's voice search: typed into the open keyboard, otherwise searched for
    /// on all of Reddit.
    pub fn voice_text(&mut self, text: String, keyboard_open: bool) {
        if keyboard_open {
            self.store.incoming = Incoming { seq: self.store.incoming.seq.wrapping_add(1), text, done: false };
        } else {
            self.store.prefs.remember_search(&text);
            store::store_prefs(&self.store.prefs);
            self.store.nav_request = Some(RdArg::Feed(Feed::Search { q: text, sub: None }));
        }
        self.store.bump();
    }

    /// Validates the draft; when valid, stores it (a new client ID starts a new identity, other
    /// changes keep the tokens) and reloads.
    fn save_api(&mut self, from_phone: bool) {
        match self.store.draft.validate() {
            Err(errs) => {
                self.store.errors = errs;
                self.store.toast("Check the highlighted settings", self.now_ms);
            }
            Ok(cfg) => {
                self.store.errors.clear();
                let old = self.store.saved.clone();
                let saved = merge(old.as_ref(), &cfg);
                if let Err(e) = store::store_saved(&saved) {
                    crate::log(&format!("api: save failed: {e}"));
                    self.store.toast(format!("Couldn't save: {e}"), self.now_ms);
                    return;
                }
                self.store.draft = store::Draft::from_saved(Some(&saved));
                self.store.saved = Some(saved);
                self.store.api_saves = self.store.api_saves.wrapping_add(1);
                self.store.toast(if from_phone { "Received from your phone and saved" } else { "Saved" }, self.now_ms);
                // Tokens are the old client ID's: every account on the TV ends with it.
                if let Some(old) = old.filter(|o| self.store.saved.as_ref().is_some_and(|s| s.client_id != o.client_id)) {
                    let mut gone = std::mem::take(&mut self.store.accounts);
                    if old.refresh_token.is_some() {
                        crate::accounts::upsert(&mut gone, old);
                    }
                    for a in &gone {
                        self.sync.signed_out(&mut self.store.prefs, a, false);
                        revoke(a);
                    }
                    crate::accounts::store(&self.store.accounts);
                    self.account_changed();
                } else {
                    self.reset_session();
                }
                self.notify_all();
            }
        }
    }

    // ------------------------------------------------------------------ Reddit requests

    fn load_feed(&mut self, from: MachineId, key: FeedKey, more: bool) {
        let Some(s) = self.session() else { return };
        let now = self.now_ms;
        let st = self.store.feeds.entry(key.clone()).or_default();
        st.used = now;
        if st.loading || (more && (st.done || st.after.is_none())) {
            return;
        }
        st.loading = true;
        st.reloading = !more;
        if !more {
            st.error = None;
        }
        let after = if more { st.after.clone() } else { None };
        let epoch = self.epoch;
        let device = self.store.saved.as_ref().map(|s| s.device_id.clone()).unwrap_or_default();
        if key.feed == Feed::History {
            // The posts opened on this TV are kept here, not asked for.
            let ids = self.store.read.after(after.as_deref());
            self.spawn(from, "feed", move || Work::Feed { epoch, key, more, result: Ok(crate::history::page(&ids)) });
            return;
        }
        self.spawn(from, "feed", move || {
            let (path, q) = key.feed.request(key.sort, key.time, after.as_deref(), 50);
            let q: Vec<(&str, &str)> = q.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let result = s.get(&path, &q, Priority::Page).and_then(|r| model::parse_posts(&r.json)).map(|l| (l.items, l.after));
            if let Err(e) = &result {
                crate::log(&format!("feed {path}: {e}"));
            }
            let _ = device;
            Work::Feed { epoch, key, more, result }
        });
        self.save_token_later(from);
    }

    /// After a request, keep a refreshed token on disk (one job that waits for the others).
    fn save_token_later(&mut self, from: MachineId) {
        let Some(s) = self.session.clone() else { return };
        let Some(device) = self.store.saved.as_ref().map(|s| s.device_id.clone()) else { return };
        let epoch = self.epoch;
        self.spawn(from, "token", move || {
            std::thread::sleep(std::time::Duration::from_secs(4));
            Work::Saved { epoch, saved: s.to_saved(&device) }
        });
    }

    fn default_comment_sort(&self) -> CommentSort {
        CommentSort::from_key(self.store.prefs.get("comment_sort")).unwrap_or(CommentSort::Confidence)
    }

    /// Loads thread `key` unless it is here, whole, recent and in this sort. Loaded again in the
    /// same sort, the fresh copy is merged over the old one (what was opened stays open).
    fn load_thread(&mut self, from: MachineId, key: String, sort: Option<CommentSort>, reload: bool) {
        if self.session().is_none() {
            return;
        }
        let default_sort = self.default_comment_sort();
        let st = self.store.threads.entry(key.clone()).or_insert_with(|| new_thread(default_sort));
        let sort = sort.unwrap_or(st.sort);
        // A preview's light load on its way does not hold back the whole thread.
        if st.loading && !st.partial {
            return;
        }
        let whole = st.fetched_at > 0 && !st.partial;
        let recent = rd_core::now_secs().saturating_sub(st.fetched_at) <= THREAD_FRESH_SECS;
        if !reload && whole && recent && st.sort == sort {
            return;
        }
        let merge = whole && st.sort == sort;
        // Over a preview: until the whole thread arrives it is not whole, so a failed load leaves
        // it to load again on the next open (and no visit is recorded from the preview).
        if st.partial {
            st.fetched_at = 0;
        }
        st.loading = true;
        st.partial = false;
        st.error = None;
        st.sort = sort;
        self.fetch_thread(from, key, sort, false, merge, Priority::Page);
    }

    /// Live mode's poll: thread `key` again, merged in (or a first try after a failed load); it
    /// waits for room under the rate limit.
    fn refresh_thread(&mut self, from: MachineId, key: String) {
        // The thread was dropped (a sign-in or sign-out meanwhile): Live mode loads it again.
        let Some(st) = self.store.threads.get_mut(&key) else {
            self.load_thread(from, key, Some(CommentSort::New), false);
            return;
        };
        if st.loading || st.partial {
            return;
        }
        st.loading = true;
        let (sort, merge) = (st.sort, st.fetched_at > 0);
        self.fetch_thread(from, key, sort, false, merge, Priority::Prefetch);
    }

    /// The feed preview's few top comments of post `id`, when nothing of its thread is here.
    fn prefetch_thread(&mut self, from: MachineId, id: String) {
        if self.session().is_none() || self.store.threads.contains_key(&id) {
            return;
        }
        let sort = self.default_comment_sort();
        let mut st = new_thread(sort);
        st.loading = true;
        st.partial = true;
        self.store.threads.insert(id.clone(), st);
        self.fetch_thread(from, id, sort, true, false, Priority::Prefetch);
    }

    /// Fetches thread `key` in the background: the light preview listing when `partial`.
    fn fetch_thread(&mut self, from: MachineId, key: String, sort: CommentSort, partial: bool, merge: bool, priority: Priority) {
        let Some(s) = self.session() else { return };
        let epoch = self.epoch;
        self.spawn(from, "thread", move || {
            let (post, focus) = store::split_thread_key(&key);
            let (path, q) = if partial { listing::thread_preview_request(post, sort) } else { listing::thread_request(post, sort, focus) };
            let q: Vec<(&str, &str)> = q.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let result = s
                .get(&path, &q, priority)
                .and_then(|r| comments::parse_thread(&r.json))
                .map(|t| (t.post, t.comments))
                .map_err(|e| {
                    // The details go to the log; the page says it plainly.
                    crate::log(&format!("{path}: {e}"));
                    crate::errors::plain(&e)
                });
            Work::Thread { epoch, id: key, sort, partial, merge, result }
        });
    }

    fn more_comments(&mut self, from: MachineId, post: String, more_id: String) {
        let Some(s) = self.session() else { return };
        let Some(st) = self.store.threads.get_mut(&post) else { return };
        let Some(more) = find_more(&st.tree, &more_id).cloned() else { return };
        if !st.loading_more.insert(more_id.clone()) {
            return;
        }
        let sort = st.sort;
        let epoch = self.epoch;
        let post_id = store::split_thread_key(&post).0.to_string();
        self.spawn(from, "more", move || {
            // Focused listings (Reddit blocks /api/morechildren since late October 2026).
            let focused = |id: &str| -> Result<Vec<Node>, String> {
                let (path, q) = comments::focused_request(&post_id, id, sort.key());
                let q: Vec<(&str, &str)> = q.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
                s.get(&path, &q, Priority::Page).and_then(|r| comments::parse_thread(&r.json)).map(|t| t.comments).map_err(|e| e.to_string())
            };
            let wanted = more.children.clone();
            let mut things: Vec<Node> = Vec::new();
            let mut got: HashSet<String> = HashSet::new();
            let mut error = None;
            // A row of replies: one listing of the parent brings them all.
            if let Some(parent) = more.parent_id.strip_prefix("t1_") {
                match focused(parent) {
                    Ok(nodes) => {
                        let (t, g) = comments::take_wanted_replies(nodes, &wanted);
                        things = t;
                        got = g;
                    }
                    Err(e) => error = Some(e),
                }
            }
            // Top-level rows (and whatever the parent's listing left out): one comment at a time.
            let mut asked = 0;
            for id in &wanted {
                if got.contains(id) || asked >= comments::FOCUSED_BATCH || error.is_some() && things.is_empty() && asked > 0 {
                    continue;
                }
                asked += 1;
                match focused(id) {
                    Ok(nodes) => {
                        let mut flat = Vec::new();
                        comments::flatten_nodes(nodes, &mut flat);
                        for n in flat {
                            if let Node::Comment(c) = &n {
                                if !got.insert(c.id.clone()) {
                                    continue;
                                }
                            }
                            things.push(n);
                        }
                        got.insert(id.clone());
                    }
                    Err(e) => {
                        crate::log(&format!("more: {id}: {e}"));
                        error.get_or_insert(e);
                    }
                }
            }
            let remaining: Vec<String> = wanted.into_iter().filter(|w| !got.contains(w)).collect();
            let result = if things.is_empty() { Err(error.unwrap_or_else(|| "nothing came back".into())) } else { Ok((things, remaining)) };
            Work::More { epoch, post, more_id, result }
        });
    }

    fn resolve_imgur(&mut self, from: MachineId, id: &str) {
        let Some(p) = self.store.posts.get(id) else { return };
        let Media::Imgur(r) = &p.media else { return };
        if !self.store.imgur_pending.insert(id.to_string()) {
            return;
        }
        let r = r.clone();
        let url = media::imgur_api(&r);
        let client = self.store.prefs.imgur_id().to_string();
        let id = id.to_string();
        self.spawn(from, "remote-media", move || {
            let http = rd_core::session::http_client();
            let get = |auth: String| {
                http.get(&url)
                    .header("Authorization", auth)
                    .header("User-Agent", rd_core::ua::user_agent(rd_core::ua::host_platform(), None))
                    .send()
                    .ok()
                    .filter(|r| r.status().is_success())
                    .and_then(|r| r.json::<serde_json::Value>().ok())
            };
            let media = match &r {
                media::ImgurRef::Redgifs(_) => redgifs_token(&http).and_then(|t| get(format!("Bearer {t}"))).and_then(|v| media::parse_redgifs(&v)),
                media::ImgurRef::Streamable(_) => http.get(&url).send().ok().filter(|r| r.status().is_success()).and_then(|r| r.json::<serde_json::Value>().ok()).and_then(|v| media::parse_streamable(&v)),
                _ => get(format!("Client-ID {client}")).and_then(|v| media::parse_imgur(&v)),
            };
            if media.is_none() {
                crate::log(&format!("{} {url}: no media", r.service()));
            }
            Work::Imgur { id, media }
        });
    }

    /// Resolves the Imgur posts of loaded feeds (a handful at a time).
    fn resolve_visible_imgur(&mut self) {
        let ids: Vec<String> = self
            .store
            .posts
            .values()
            .filter(|p| matches!(p.media, Media::Imgur(_)) && !self.store.imgur_pending.contains(&p.post.id))
            .map(|p| p.post.id.clone())
            .take(12)
            .collect();
        for id in ids {
            self.resolve_imgur(MachineId::Nav, &id);
        }
    }

    fn load_about(&mut self, from: MachineId, sub: String) {
        let Some(s) = self.session() else { return };
        if self.store.about.contains_key(&sub.to_ascii_lowercase()) {
            return;
        }
        let epoch = self.epoch;
        self.spawn(from, "about", move || {
            let result = s
                .get(&format!("/r/{sub}/about"), &[], Priority::Page)
                .map(|r| {
                    let d = &r.json["data"];
                    SubAbout {
                        sub: Subreddit::from_json(d),
                        subscribed: d["user_is_subscriber"].as_bool().unwrap_or(false),
                        active: d["active_user_count"].as_i64().or_else(|| d["accounts_active"].as_i64()).unwrap_or(0),
                    }
                })
                .map_err(|e| e.to_string());
            Work::About { epoch, sub, result }
        });
    }

    fn load_multis(&mut self, from: MachineId) {
        let Some(s) = self.session() else { return };
        if self.store.multis.loading || !s.is_signed_in() {
            return;
        }
        self.store.multis.loading = true;
        self.store.multis.error = None;
        let epoch = self.epoch;
        self.spawn(from, "multis", move || {
            // The details go to the log; the page says it plainly.
            let result = s.get("/api/multi/mine", &[], Priority::Page).and_then(|r| model::parse_multis(&r.json)).map_err(|e| {
                crate::log(&format!("custom feeds: {e}"));
                crate::errors::plain(&e)
            });
            Work::Multis { epoch, result }
        });
    }

    fn load_sub_info(&mut self, from: MachineId, sub: String, reload: bool) {
        let Some(s) = self.session() else { return };
        let page = self.store.sub_pages.entry(sub.to_ascii_lowercase()).or_default();
        if page.loading || (page.info.is_some() && !reload) {
            return;
        }
        page.loading = true;
        page.error = None;
        let epoch = self.epoch;
        self.spawn(from, "subinfo", move || {
            let result = s
                .get(&format!("/r/{sub}/about"), &[], Priority::Page)
                .and_then(|r| model::parse_sub_info(&r.json))
                .map(|info| {
                    // A subreddit whose rules do not load still has its page.
                    let rules = match s.get(&format!("/r/{sub}/about/rules"), &[], Priority::Page) {
                        Ok(r) => model::parse_rules(&r.json),
                        Err(e) => {
                            crate::log(&format!("rules r/{sub}: {e}"));
                            Vec::new()
                        }
                    };
                    (info, rules)
                })
                .map_err(|e| {
                    crate::log(&format!("about r/{sub}: {e}"));
                    missing_place(e, &format!("r/{sub}"))
                });
            Work::SubInfo { epoch, sub, result }
        });
    }

    fn load_profile(&mut self, from: MachineId, name: String, reload: bool) {
        let Some(s) = self.session() else { return };
        let p = self.store.profiles.entry(name.to_ascii_lowercase()).or_default();
        if p.loading || (p.info.is_some() && !reload) {
            return;
        }
        p.loading = true;
        p.error = None;
        let epoch = self.epoch;
        self.spawn(from, "profile", move || {
            let result = s.get(&format!("/user/{name}/about"), &[], Priority::Page).and_then(|r| model::parse_user(&r.json)).map_err(|e| {
                crate::log(&format!("about u/{name}: {e}"));
                missing_place(e, &format!("u/{name}"))
            });
            Work::Profile { epoch, name, result }
        });
    }

    fn load_user_items(&mut self, from: MachineId, key: FeedKey, more: bool) {
        let Some(s) = self.session() else { return };
        let st = self.store.user_pages.entry(key.clone()).or_default();
        if st.loading || (more && (st.done || st.after.is_none())) {
            return;
        }
        st.loading = true;
        if !more {
            st.error = None;
        }
        let after = if more { st.after.clone() } else { None };
        let epoch = self.epoch;
        self.spawn(from, "user", move || {
            let (path, q) = key.feed.request(key.sort, key.time, after.as_deref(), 50);
            let q: Vec<(&str, &str)> = q.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let result = s.get(&path, &q, Priority::Page).and_then(|r| comments::parse_things(&r.json)).map(|l| (l.items, l.after)).map_err(|e| {
                crate::log(&format!("user {path}: {e}"));
                crate::errors::plain(&e)
            });
            Work::UserItems { epoch, key, more, result }
        });
    }

    /// Keeps a post that arrived outside a feed; one resolved before (Imgur) keeps its media, and
    /// its new comments since the last visit are counted as a feed counts them.
    fn keep_post(&mut self, p: Post) {
        let mut item = PostItem::new(p);
        if let (Some(old), Media::Imgur(_)) = (self.store.posts.get(&item.post.id), &item.media) {
            if !matches!(old.media, Media::Imgur(_)) {
                item.media = old.media.clone();
            }
        }
        item.new_comments = self.store.seen.grown(&item.post.id, item.post.num_comments);
        self.store.posts.insert(item.post.id.clone(), item);
    }

    fn load_subs(&mut self, from: MachineId, mine: bool) {
        let Some(s) = self.session() else { return };
        let list = if mine { &mut self.store.subs_mine } else { &mut self.store.subs_popular };
        if list.loading {
            return;
        }
        list.loading = true;
        let epoch = self.epoch;
        self.spawn(from, "subs", move || {
            let mut all = Vec::new();
            let mut after: Option<String> = None;
            let path = if mine { "/subreddits/mine/subscriber" } else { "/subreddits/popular" };
            let result = loop {
                let mut q = vec![("limit", "100")];
                if let Some(a) = &after {
                    q.push(("after", a.as_str()));
                }
                match s.get(path, &q, Priority::Page).and_then(|r| model::parse_subreddits(&r.json)) {
                    Ok(l) => {
                        all.extend(l.items);
                        after = l.after;
                        if after.is_none() || !mine || all.len() >= 1000 {
                            break Ok(all);
                        }
                    }
                    Err(e) => break Err(e.to_string()),
                }
            };
            Work::Subs { epoch, mine, query: None, result }
        });
    }

    fn search_subs(&mut self, from: MachineId, q: String) {
        let Some(s) = self.session() else { return };
        self.store.subs_search = (q.clone(), store::SubList { loading: true, ..Default::default() });
        let epoch = self.epoch;
        self.spawn(from, "subsearch", move || {
            let result = s
                .get("/subreddits/search", &[("q", q.as_str()), ("limit", "50"), ("include_over_18", "on")], Priority::Page)
                .and_then(|r| model::parse_subreddits(&r.json))
                .map(|l| l.items)
                .map_err(|e| e.to_string());
            Work::Subs { epoch, mine: false, query: Some(q), result }
        });
    }

    fn need_sign_in(&mut self) -> bool {
        if self.store.signed_in() {
            return false;
        }
        self.store.toast("Sign in to vote, save, join and reply: side menu \u{203a} Sign in", self.now_ms);
        true
    }

    /// Runs a signed-in POST in the background; `settle` then hears whether it worked.
    fn action(
        &mut self,
        from: MachineId,
        req: (&'static str, Vec<(String, String)>),
        settle: Option<Settle>,
        ok_toast: Option<String>,
    ) {
        let Some(s) = self.session() else { return };
        self.spawn(from, "action", move || {
            let (path, fields) = req;
            let f: Vec<(&str, &str)> = fields.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let error = s.post(path, &f).err().map(|e| {
                crate::log(&format!("{path}: {e}"));
                crate::errors::plain(&e)
            });
            Work::Action { settle, error, ok_toast }
        });
    }

    fn vote(&mut self, from: MachineId, fullname: String, dir: i8) {
        if self.need_sign_in() {
            return;
        }
        let want = match dir {
            1 => Some(true),
            -1 => Some(false),
            _ => None,
        };
        let Some(before) = vote_of(&mut self.store, &fullname) else { return };
        let (key, name) = (format!("vote {fullname}"), fullname.clone());
        let seq = self.store.flights.begin(&key, before);
        set_vote(&mut self.store, &fullname, want);
        self.store.bump();
        let settle: Settle = Box::new(move |s, ok| {
            if let Some(v) = s.flights.end(&key, seq, ok.then_some(want)) {
                set_vote(s, &name, v);
            }
        });
        self.action(from, listing::vote(&fullname, dir), Some(settle), None);
    }

    fn save_thing(&mut self, from: MachineId, fullname: String, on: bool) {
        if self.need_sign_in() {
            return;
        }
        let (key, name) = (format!("save {fullname}"), fullname.clone());
        let seq = self.store.flights.begin(&key, Some(!on));
        set_saved(&mut self.store, &fullname, on);
        self.store.bump();
        let settle: Settle = Box::new(move |s, ok| {
            if let Some(v) = s.flights.end(&key, seq, ok.then_some(Some(on))) {
                set_saved(s, &name, v == Some(true));
            }
        });
        self.action(from, listing::save(&fullname, on), Some(settle), Some(if on { "Saved".into() } else { "Removed from saved".into() }));
    }

    /// Asks for the user's name and unread count (at start, after a sign-in or switch, and every
    /// two minutes from `drain`).
    fn refresh_me(&mut self) {
        self.me_at = self.now_ms;
        let Some(s) = self.session() else { return };
        if !s.is_signed_in() {
            return;
        }
        self.me_busy = true;
        let (epoch, asked) = (self.epoch, self.unread_gen);
        self.spawn(MachineId::Nav, "me", move || match s.get("/api/v1/me", &[], Priority::Prefetch) {
            Ok(r) => Work::Me { epoch, asked, name: r.json["name"].as_str().map(str::to_string), unread: r.json["inbox_count"].as_i64() },
            Err(e) => {
                crate::log(&format!("me: {e}"));
                Work::Me { epoch, asked, name: None, unread: None }
            }
        });
    }

    /// `more` messages arrived: say so (from whom, when it is one), if the user wants to know.
    fn announce(&mut self, more: i64) {
        if !self.store.prefs.on("inbox_alerts") {
            return;
        }
        if more > 1 {
            self.tell(crate::inbox::alert(more, None));
            return;
        }
        let Some(s) = self.session() else { return };
        let epoch = self.epoch;
        self.spawn(MachineId::Nav, "unread", move || {
            let newest = s.get("/message/unread", &[("limit", "1")], Priority::Prefetch).map(|r| crate::inbox::parse_messages(&r.json));
            if let Err(e) = &newest {
                crate::log(&format!("unread: {e}"));
            }
            Work::NewMessage { epoch, from: newest.ok().and_then(|m| m.first().and_then(crate::inbox::sender)) }
        });
    }

    /// News for the user: a toast on screen, or the TV's notification while the app is hidden.
    fn tell(&mut self, msg: String) {
        if self.foreground {
            self.store.toast(msg, self.now_ms);
        } else {
            crate::inbox::system_toast(&msg);
        }
    }

    fn load_inbox(&mut self, from: MachineId) {
        let Some(s) = self.session() else { return };
        if self.store.inbox.loading {
            return;
        }
        self.store.inbox.loading = true;
        let epoch = self.epoch;
        self.spawn(from, "inbox", move || {
            let result = s.get("/message/inbox", &[("limit", "50")], Priority::Page).map(|r| crate::inbox::parse_messages(&r.json)).map_err(|e| e.to_string());
            Work::Inbox { epoch, result }
        });
    }

    // ------------------------------------------------------------------ sign-in

    fn signin_start(&mut self) {
        let Some(saved) = self.store.saved.clone() else {
            self.store.toast("Enter your Reddit API settings first", self.now_ms);
            return;
        };
        let Ok(client) = rd_core::auth::ClientId::parse(&saved.client_id) else { return };
        self.signin_nonce = rd_core::random_token(16);
        // The state carries the sign-in page's host:port, so rdtnative's callback page hands the
        // code straight back to this TV (from a phone, a computer or the TV's own browser).
        let nonce = self.signin_nonce.clone();
        let mut url = String::new();
        let phone = rd_phone::PhoneForm::start_with(
            true,
            |host| {
                let state = rd_core::auth::State { nonce, tv: Some(host.to_string()) };
                url = rd_core::auth::authorize_url(&client, saved.redirect(), &state.encode());
                signin_form(&url, saved.redirect())
            },
            Box::new(signin_validator(self.signin_nonce.clone())),
        )
        .ok();
        self.signin_authorize = url;
        self.signin_browser = false;
        let auto = phone.as_ref().and_then(|p| p.url.rsplit_once('/')).map(|(base, _)| format!("{base}/"));
        self.store.signin = Some(SignInView {
            phone_url: phone.as_ref().map(|p| p.url.clone()),
            auto_redirect: auto,
            busy: false,
            error: None,
        });
        self.signin_phone = phone;
    }

    /// Opens Reddit's approve page in the TV's browser. Reddit sends the browser to the redirect
    /// URI, which must hand the code back to the sign-in page's server: rdtnative's callback page
    /// does (the state names the server), and so does the server's own address.
    fn signin_on_tv(&mut self, from: MachineId) {
        let Some(v) = self.store.signin.as_ref().filter(|v| v.phone_url.is_some()) else {
            self.store.toast("Choose \u{201c}New address\u{201d} first", self.now_ms);
            return;
        };
        let redirect = self.store.saved.as_ref().map(|s| s.redirect().to_string()).unwrap_or_default();
        if redirect != rd_core::DEFAULT_REDIRECT_URI && v.auto_redirect.as_deref() != Some(redirect.as_str()) {
            self.store.toast("Your app's redirect URI cannot come back to the TV: use a phone or computer", self.now_ms);
            return;
        }
        // The sign-in page's server catches Reddit's redirect on its own thread; this app may be
        // in the background meanwhile, so a watcher closes the browser and comes back.
        if !std::mem::replace(&mut self.signin_browser, true) {
            if let Some(done) = self.signin_phone.as_ref().map(|p| p.submitted()) {
                let _ = plx_base::task::spawn("browser-watch", move || {
                    let end = std::time::Instant::now() + std::time::Duration::from_secs(900);
                    while std::time::Instant::now() < end {
                        if done.load(std::sync::atomic::Ordering::SeqCst) {
                            crate::player::close_browser_and_return();
                            return;
                        }
                        // The form is gone (sign-in closed) and never got a submission.
                        if std::sync::Arc::strong_count(&done) == 1 {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(300));
                    }
                });
            }
        }
        let url = self.signin_authorize.clone();
        self.store.toast("Opening Reddit in the TV's browser\u{2026}", self.now_ms);
        self.spawn(from, "browser", move || match crate::player::launch_browser(&url) {
            Ok(()) => Work::Action { settle: None, error: None, ok_toast: None },
            Err(e) => {
                crate::log(&format!("browser: {e}"));
                Work::Action { settle: None, error: Some("The TV's browser did not open. Use a phone or computer.".into()), ok_toast: None }
            }
        });
    }

    fn signin_stop(&mut self) {
        self.signin_phone = None;
        self.store.signin = None;
    }

    fn poll_signin_phone(&mut self) {
        let Some(p) = &self.signin_phone else { return };
        if let Some(values) = p.take() {
            let text = values.get("callback").cloned().unwrap_or_default();
            self.signin_phone = None;
            if let Some(v) = self.store.signin.as_mut() {
                v.phone_url = None;
            }
            self.signin_code(&text);
            self.notify_signin_screen();
        } else if !p.running() {
            // The page's lifetime ran out while Sign in is still open: a fresh one (new address).
            self.signin_phone = None;
            let busy = self.store.signin.as_ref().is_some_and(|v| v.busy);
            if self.store.signin.is_some() && !busy {
                self.signin_start();
            } else if let Some(v) = self.store.signin.as_mut() {
                v.phone_url = None;
            }
        }
    }

    /// The user brought back a callback address or a code: trade it for tokens.
    fn signin_code(&mut self, text: &str) {
        if let Err(e) = check_signin_state(text, &self.signin_nonce) {
            if let Some(v) = self.store.signin.as_mut() {
                v.error = Some(e);
            }
            return;
        }
        let code = match rd_core::auth::parse_callback(text) {
            Ok(rd_core::auth::Callback::Code { code, .. }) => code,
            Ok(rd_core::auth::Callback::Denied { error, .. }) => {
                if let Some(v) = self.store.signin.as_mut() {
                    v.error = Some(format!("Reddit said: {error}"));
                }
                return;
            }
            Err(e) => {
                if let Some(v) = self.store.signin.as_mut() {
                    v.error = Some(e);
                }
                return;
            }
        };
        let Some(saved) = self.store.saved.clone() else { return };
        if let Some(v) = self.store.signin.as_mut() {
            v.busy = true;
            v.error = None;
        }
        self.spawn(self.signin_from.unwrap_or(MachineId::Nav), "signin", move || {
            let result = (|| -> Result<Saved, String> {
                let http = rd_core::session::http_client();
                let client = rd_core::auth::ClientId::parse(&saved.client_id)?;
                let ua = saved.user_agent.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| rd_core::ua::user_agent(rd_core::ua::host_platform(), None));
                let t = rd_core::auth::post_token(&http, &ua, &client, &rd_core::auth::Grant::Code { code: &code, redirect_uri: saved.redirect() })
                    .map_err(|e| e.to_string())?;
                let mut next = saved.clone();
                next.refresh_token = t.refresh.clone();
                next.access_token = Some(t.access.clone());
                next.expires_at = t.expires_at;
                if next.refresh_token.is_none() {
                    return Err("Reddit gave no refresh token (ask for a permanent sign-in)".into());
                }
                let s = Session::from_saved(http, &next, rd_core::ua::host_platform()).ok_or("bad client ID")?;
                next.username = Some(s.fetch_username().map_err(|e| e.to_string())?);
                Ok(next)
            })();
            Work::SignedIn { result }
        });
    }

    /// Signs out of the account in use and forgets it on this TV; browsing goes on without an
    /// account. `tell_reddit` revokes the sign-in (not when Reddit already refused it).
    fn sign_out(&mut self, tell_reddit: bool) {
        let Some(saved) = self.store.saved.clone() else { return };
        let _ = store::store_saved(&crate::accounts::signed_out(&saved));
        if let Some(name) = &saved.username {
            crate::accounts::remove(&mut self.store.accounts, name);
            crate::accounts::store(&self.store.accounts);
        }
        self.sync.signed_out(&mut self.store.prefs, &saved, !tell_reddit);
        if tell_reddit {
            revoke(&saved);
        }
        self.store.saved = Some(crate::accounts::signed_out(&saved));
        self.account_changed();
    }

    /// Reddit no longer takes the sign-in (revoked, expired, or every fresh token refused): sign
    /// out here without revoking. Sign in opens, with the reason, once the user is on a page they
    /// browse (the frame loop waits for one: not over a video, nor in the background); while the
    /// app is hidden the TV says so at once.
    fn sign_in_lost(&mut self, why: AuthLost) {
        // On another device the user may have signed in again already.
        if let Some(mut s) = self.store.saved.clone() {
            if let Some(token) = self.sync.newer_token(&s) {
                crate::log("account: Reddit refused the sign-in; trying another device's");
                (s.refresh_token, s.access_token, s.expires_at) = (Some(token), None, 0);
                let _ = store::store_saved(&s);
                crate::accounts::upsert(&mut self.store.accounts, s.clone());
                crate::accounts::store(&self.store.accounts);
                self.store.saved = Some(s);
                self.account_changed();
                return;
            }
        }
        crate::log("account: Reddit refused the sign-in; signing out");
        match self.store.saved.clone() {
            // It may still work on the other devices, so it stays in the list.
            Some(s) if why == AuthLost::Refused && self.sync.is_shared(&s) => {
                let without = crate::accounts::signed_out(&s);
                let _ = store::store_saved(&without);
                self.store.saved = Some(without);
                self.account_changed();
            }
            _ => self.sign_out(false),
        }
        self.store.signin_lost = true;
        if !self.foreground {
            crate::inbox::system_toast(crate::i18n::tr("Your Reddit sign-in expired. Sign in again."));
        }
    }

    /// Uses account `name` ("" browses without an account); the one in use stays on the TV.
    fn switch_account(&mut self, name: &str) {
        let Some(cur) = self.store.saved.clone() else { return };
        if self.store.username().map_or(name.is_empty(), |u| u.eq_ignore_ascii_case(name)) {
            return;
        }
        let Some(next) = crate::accounts::switch_to(&self.store.accounts, &cur, name) else { return };
        if let Err(e) = store::store_saved(&next) {
            self.store.toast(format!("Couldn't save the account: {e}"), self.now_ms);
            return;
        }
        if cur.refresh_token.is_some() {
            crate::accounts::upsert(&mut self.store.accounts, cur);
            crate::accounts::store(&self.store.accounts);
        }
        self.store.saved = Some(next);
        // Votes and saves on the posts are the previous account's.
        self.store.posts.clear();
        self.account_changed();
        let msg = if name.is_empty() { crate::i18n::tr("Browsing without an account").to_string() } else { crate::i18n::tr("Switched to u/{}").replace("{}", name) };
        self.store.toast(msg, self.now_ms);
    }

    /// Forgets account `name` on this TV and with Reddit (the one in use: a sign-out).
    fn remove_account(&mut self, name: &str) {
        if crate::accounts::in_use(&self.store, name) {
            self.sign_out(true);
            self.store.toast("Signed out", self.now_ms);
            return;
        }
        if let Some(a) = crate::accounts::remove(&mut self.store.accounts, name) {
            crate::accounts::store(&self.store.accounts);
            self.sync.signed_out(&mut self.store.prefs, &a, false);
            revoke(&a);
            self.store.toast(crate::i18n::tr("Removed u/{}").replace("{}", name), self.now_ms);
        }
    }

    /// The account in use changed (signed in, out or switched): the previous one's inbox and
    /// cached pages go, and the new one's unread count is asked.
    fn account_changed(&mut self) {
        self.store.unread = 0;
        self.store.messages.clear();
        self.store.inbox = Default::default();
        self.unread_known = false;
        self.reset_session();
        self.refresh_me();
    }

    fn typed(&mut self, from: MachineId, t: Typing, text: String) {
        let text = text.trim().to_string();
        match t {
            Typing::Api(f) => {
                self.store.draft.set(f, text);
                self.store.errors.retain(|e| e.field != f.key());
            }
            Typing::ImgurId => {
                self.store.prefs.imgur_client_id = (!text.is_empty()).then_some(text);
                store::store_prefs(&self.store.prefs);
                // Posts that could not be resolved with the old ID get another try.
                self.store.imgur_pending.clear();
                self.store.toast("Imgur client ID saved", self.now_ms);
            }
            Typing::FilterWord if !text.is_empty() => {
                if !self.store.prefs.filter_words.iter().any(|w| w.eq_ignore_ascii_case(&text)) {
                    self.store.prefs.filter_words.push(text);
                }
                store::store_prefs(&self.store.prefs);
            }
            Typing::FilterSub if !text.is_empty() => {
                let s = text.trim_start_matches("r/").trim_start_matches("/r/").to_string();
                if !self.store.prefs.filter_subs.iter().any(|w| w.eq_ignore_ascii_case(&s)) {
                    self.store.prefs.filter_subs.push(s);
                }
                store::store_prefs(&self.store.prefs);
            }
            Typing::Search { .. } if !text.is_empty() => {
                self.store.prefs.remember_search(&text);
                store::store_prefs(&self.store.prefs);
            }
            Typing::FindSub if !text.is_empty() => self.search_subs(from, text),
            Typing::Reply { parent, post } if !text.is_empty() => self.reply(from, parent, post, text),
            Typing::SignInCode if !text.is_empty() => self.signin_code(&text),
            Typing::SyncServer => self.sync.set_server(&mut self.store, &text),
            Typing::DeviceName(key) => {
                if let Some(Err(e)) = self.sync.app().map(|app| crate::devices::rename(&app, &key, &text)) {
                    self.store.toast(format!("{} {e}", crate::i18n::tr("This could not be saved:")), self.now_ms);
                }
            }
            Typing::SyncSheet if !text.is_empty() => self.sync.recover(&mut self.store, &text),
            Typing::SyncCode | Typing::SyncPassword => {
                if let Some(c) = self.sync.connecting() {
                    c.enter(&text);
                }
            }
            Typing::IdleSub => {
                let sub = text.trim_start_matches("/r/").trim_start_matches("r/");
                self.store.prefs.idle_sub = (!sub.is_empty()).then(|| sub.to_string());
                store::store_prefs(&self.store.prefs);
            }
            _ => {}
        }
        self.store.bump();
    }

    fn reply(&mut self, from: MachineId, parent: String, post: String, text: String) {
        // A draft until Reddit has it: whatever goes wrong, Reply on the same parent brings it back.
        self.store.set_draft(parent.clone(), text.clone());
        if self.need_sign_in() {
            return;
        }
        let Some(s) = self.session() else { return };
        self.store.toast("Sending the reply\u{2026}", self.now_ms);
        self.spawn(from, "reply", move || {
            let (path, fields) = listing::reply(&parent, &text);
            let f: Vec<(&str, &str)> = fields.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            let result = s
                .post(path, &f)
                .map_err(|e| e.to_string())
                .and_then(|r| {
                    let errs = r.json["json"]["errors"].as_array().cloned().unwrap_or_default();
                    if let Some(e) = errs.first() {
                        return Err(e.as_array().and_then(|a| a.get(1)).and_then(|m| m.as_str()).unwrap_or("Reddit refused it").to_string());
                    }
                    let thing = r.json["json"]["data"]["things"][0].clone();
                    Ok(comments::parse_morechildren(&serde_json::json!({ "json": { "data": { "things": [thing] } } })).ok().and_then(|mut v| v.pop()))
                });
            Work::Replied { parent, post, result }
        });
    }
}

/// RedGIFs' temporary token, fetched once and kept for 20 hours. RedGIFs ties it to the
/// User-Agent that asked for it (another one gets 401), so it goes with the gif requests' one.
fn redgifs_token(http: &reqwest::blocking::Client) -> Option<String> {
    static TOKEN: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);
    if let Some((t, at)) = TOKEN.lock().unwrap().clone() {
        if at.elapsed() < std::time::Duration::from_secs(20 * 3600) {
            return Some(t);
        }
    }
    let v: serde_json::Value = http
        .get(media::REDGIFS_TOKEN_URL)
        .header("User-Agent", rd_core::ua::user_agent(rd_core::ua::host_platform(), None))
        .send()
        .ok()?
        .json()
        .ok()?;
    let t = v["token"].as_str()?.to_string();
    *TOKEN.lock().unwrap() = Some((t.clone(), std::time::Instant::now()));
    Some(t)
}

/// The sign-in page the TV serves while Sign in is open: typed into a computer's browser (a
/// short address) or opened from the QR code on a phone. It links to Reddit's approve page and
/// takes the address Reddit sent the browser to; when the app's redirect URI points at this
/// server, Reddit's redirect lands here and signs in by itself.
fn signin_form(authorize_url: &str, redirect: &str) -> rd_phone::Form {
    let mut form = rd_phone::Form::new("rdtnative: sign in");
    form.short = true;
    form.paste_submits = true;
    form.catch_redirect = Some("callback".into());
    form.submit = "Send to the TV".into();
    form.steps = vec![
        "Press \"Approve on Reddit\" below, log in to Reddit if asked, and press Allow.".into(),
        "If your redirect URI is rdtnative's page (or this TV's address), that's all: the browser shows \"Sent to the TV.\" and the TV signs in by itself. Nothing to copy.".into(),
        "Otherwise the browser ends up on your redirect URI's address (it has code= in it). Copy all of it, come back to this page and paste it below: pasting sends it to the TV at once. This page works for 10 minutes; after that, use the new address the TV shows.".into(),
    ];
    form.action = Some(("Approve on Reddit".into(), authorize_url.to_string()));
    form.fields.push(
        rd_phone::Field::new("callback", "The address you copied, with code= in it (or just the code)")
            .kind(rd_phone::Kind::Url)
            .placeholder("…?state=…&code=…")
            .max_len(2048),
    );
    // A redirect URI that is not a web address (myapp://...), fixed by the client ID: the browser
    // cannot open it and stays on Reddit's page; only Firefox's address bar and Chrome's console
    // show the address. Lead with the steps for that.
    let fixed_scheme = !redirect.starts_with("http://") && !redirect.starts_with("https://");
    if fixed_scheme {
        form.intro = vec![format!(
            "This client ID sends Reddit's answer to {redirect}, an app address that browsers can't open: after Allow, Chrome and Edge stay on Reddit's page and Firefox shows an error page. No page or app can catch it by itself, so you copy it by hand and paste it here. This can't be avoided, but you do it only once per account: the TV stays signed in. Use a computer: phones can't show this address. This page works for 10 minutes; after that, use the new address the TV shows."
        )];
        form.steps = vec![
            "Press \"Approve on Reddit\" below. Reddit opens in a new tab: log in there if asked, but don't press Allow yet.".into(),
            "If you use Chrome or Edge: in the Reddit tab, press Ctrl+Shift+J (Mac: Cmd+Option+J; or F12, then the Console tab). A panel opens. Now press Allow. The page doesn't change, but a red line appears in the panel, usually the last one: \"Failed to launch '…' because the scheme does not have a registered handler\". Select the whole line with the mouse and copy it. No red line? Press Allow again.".into(),
            "If you use Firefox: press Allow. Firefox shows an error page; click its address bar and copy all of it.".into(),
            "Switch back to this tab and paste it into the box below. Pasting sends it to the TV at once.".into(),
        ];
    }
    form.notes = vec![
        (
            "Firefox".into(),
            "With rdtnative's page as redirect URI, Firefox shows \"Sent to the TV.\" after Allow: nothing to copy. With another web address it may show an error page such as \"Unable to connect\": that's fine. The address bar holds the address: click it, copy all of it, paste it here.".into(),
        ),
        (
            "Chrome, Edge, Brave".into(),
            "With rdtnative's page as redirect URI there is nothing to copy: the TV signs in by itself. With another web address, the address bar holds that address after Allow, even on an error page: click it, copy all of it, paste it here.".into(),
        ),
        (
            "Phone".into(),
            "If the Reddit app opens instead of the browser: come back, press \"Copy link\" and paste it into the browser's address bar (an address typed or pasted there stays in the browser). On Android the button opens Chrome.\n\nWith rdtnative's page as redirect URI, the browser shows \"Sent to the TV.\" after Allow: nothing to copy. With another web address it may show an error page or ask to open another app (cancel that): copy the address from the address bar and paste it here.".into(),
        ),
        (
            "Sign in without copying".into(),
            "Nothing needs copying when your redirect URI is rdtnative's page (https://danzig666.github.io/rdtnative/callback) or this page's address without the last part (like http://192.168.1.20:8091/): Reddit's answer comes straight back and the TV signs in by itself. If you can change your client ID's redirect URI, set it to one of these and enter the same in Settings › Reddit API.".into(),
        ),
    ];
    // The steps above already cover a fixed myapp:// redirect; the notes are about other kinds.
    if fixed_scheme {
        form.notes.clear();
    }
    form.done = ("Sent to the TV.".into(), "The TV is signing in now; it says when it is done. You can close this page.".into());
    form
}

/// Tells Reddit to forget an account's sign-in, in the background (best effort).
fn revoke(a: &Saved) {
    let (Some(rt), Ok(client)) = (a.refresh_token.clone(), rd_core::auth::ClientId::parse(&a.client_id)) else { return };
    let ua = rd_core::ua::user_agent(rd_core::ua::host_platform(), None);
    let _ = plx_base::task::spawn("revoke", move || {
        if let Err(e) = rd_core::auth::revoke(&rd_core::session::http_client(), &ua, &client, &rt) {
            crate::log(&format!("revoke: {e}"));
        }
    });
}

/// Checks a sign-in page submission: a callback address or code, from this sign-in.
fn signin_validator(nonce: String) -> impl Fn(&rd_phone::Values) -> Result<(), Vec<(String, String)>> + Send + Sync {
    move |v: &rd_phone::Values| {
        let text = v.get("callback").map(String::as_str).unwrap_or("");
        let checked = rd_core::auth::parse_callback(text).map(|_| ()).and_then(|_| check_signin_state(text, &nonce));
        checked.map_err(|e| vec![("callback".to_string(), e)])
    }
}

/// A callback address carries the `state` of the sign-in it belongs to: it must be this one (a
/// bare code has none and is taken as is).
fn check_signin_state(text: &str, nonce: &str) -> Result<(), String> {
    let state = match rd_core::auth::parse_callback(text) {
        Ok(rd_core::auth::Callback::Code { state, .. } | rd_core::auth::Callback::Denied { state, .. }) => state,
        Err(_) => return Ok(()),
    };
    if state.is_empty() || rd_core::auth::State::decode(&state).nonce == nonce {
        Ok(())
    } else {
        Err("This address is from an earlier sign-in. Approve again with the current page.".into())
    }
}

/// The text for a subreddit or user that cannot be shown: Reddit answers one that does not exist
/// with 404 (and a missing subreddit's about with search results instead of its page).
fn missing_place(e: rd_core::RdError, place: &str) -> String {
    match e {
        rd_core::RdError::NotFound(_) | rd_core::RdError::Parse(_) => crate::i18n::tr("{} does not exist, or Reddit removed it.").replace("{}", place),
        e => crate::errors::plain(&e),
    }
}

/// Follows a share link's redirects (on www.reddit.com, without the API) to the post it shares.
fn resolve_share(url: &str) -> Option<rd_core::listing::RedditLink> {
    let http = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(15)).build().ok()?;
    let mut cur = url.to_string();
    for _ in 0..4 {
        let r = http.head(&cur).header("User-Agent", rd_core::ua::user_agent(rd_core::ua::host_platform(), None)).send().ok()?;
        let loc = r.headers().get("location")?.to_str().ok()?.to_string();
        let loc = if loc.starts_with('/') { format!("https://www.reddit.com{loc}") } else { loc };
        if let Some(l) = rd_core::listing::share_target(&loc) {
            return Some(l);
        }
        cur = loc;
    }
    None
}

/// How long a loaded thread is shown as it is before opening the post loads it again.
const THREAD_FRESH_SECS: u64 = 180;

/// A reload marks as new the comments written up to this long before the last load (the TV's
/// clock and Reddit's listing cache may be off by a little).
const ARRIVED_SLACK_SECS: i64 = 60;

fn new_thread(sort: CommentSort) -> ThreadState {
    ThreadState {
        tree: Vec::new(),
        toggled: HashSet::new(),
        loading: false,
        error: None,
        sort,
        loading_more: HashSet::new(),
        gen: 0,
        fetched_at: 0,
        partial: false,
        arrived: HashSet::new(),
    }
}

/// The comments of `tree` that start collapsed as the settings ask (deep replies, moderator
/// notes), as toggles of Reddit's own flag.
fn auto_collapsed(tree: &[Node], prefs: &crate::prefs::Prefs) -> HashSet<String> {
    let depth = prefs.num("collapse_depth") as u32;
    let mods = prefs.on("collapse_mod");
    fn walk(nodes: &[Node], depth: u32, max: u32, mods: bool, out: &mut HashSet<String>) {
        for n in nodes {
            if let Node::Comment(c) = n {
                let is_mod = c.stickied && (c.distinguished.as_deref() == Some("moderator") || c.author == "AutoModerator");
                let want = (max > 0 && depth >= max && !c.replies.is_empty() && depth == max) || (mods && is_mod);
                // `toggled` flips Reddit's own flag: only toggle what Reddit left open.
                if want && !c.collapsed {
                    out.insert(c.name.clone());
                }
                walk(&c.replies, depth + 1, max, mods, out);
            }
        }
    }
    let mut set = HashSet::new();
    walk(tree, 0, depth, mods, &mut set);
    set
}

/// Opens comment `name` and the comments above it (`toggled` flips Reddit's own collapsed flag).
/// Whether it is in `nodes`.
fn open_path(nodes: &[Node], name: &str, toggled: &mut HashSet<String>) -> bool {
    for n in nodes {
        if let Node::Comment(c) = n {
            if c.name == name || open_path(&c.replies, name, toggled) {
                if c.collapsed {
                    toggled.insert(c.name.clone());
                } else {
                    toggled.remove(&c.name);
                }
                return true;
            }
        }
    }
    false
}

/// Marks a post, or a comment in every thread it shows in, saved or not.
/// Hears whether a signed-in action worked: undoes what the screen showed early when not.
type Settle = Box<dyn FnOnce(&mut Store, bool) + Send>;

fn vote_of(s: &mut Store, fullname: &str) -> Option<Option<bool>> {
    if let Some(id) = fullname.strip_prefix("t3_") {
        return s.posts.get(id).map(|p| p.post.likes);
    }
    s.threads.values_mut().find_map(|st| find_comment(&mut st.tree, fullname).map(|c| c.likes))
}

/// Shows vote `want` on a post, or on a comment in every thread it shows in (the post's and a
/// comment link's).
fn set_vote(s: &mut Store, fullname: &str, want: Option<bool>) {
    if let Some(id) = fullname.strip_prefix("t3_") {
        if let Some(p) = s.posts.get_mut(id) {
            p.post.score += score_delta(p.post.likes, want);
            p.post.likes = want;
        }
        return;
    }
    for st in s.threads.values_mut() {
        if let Some(c) = find_comment(&mut st.tree, fullname) {
            c.score += score_delta(c.likes, want);
            c.likes = want;
            st.gen = st.gen.wrapping_add(1);
        }
    }
}

fn set_saved(s: &mut Store, fullname: &str, on: bool) {
    if let Some(p) = fullname.strip_prefix("t3_").and_then(|id| s.posts.get_mut(id)) {
        p.post.saved = on;
    }
    for st in s.threads.values_mut() {
        if let Some(c) = find_comment(&mut st.tree, fullname) {
            c.saved = on;
            st.gen = st.gen.wrapping_add(1);
        }
    }
}

fn score_delta(before: Option<bool>, after: Option<bool>) -> i64 {
    let v = |x: Option<bool>| match x {
        Some(true) => 1,
        Some(false) => -1,
        None => 0,
    };
    v(after) - v(before)
}

pub fn find_comment<'a>(nodes: &'a mut [Node], name: &str) -> Option<&'a mut rd_core::comments::Comment> {
    for n in nodes.iter_mut() {
        if let Node::Comment(c) = n {
            if c.name == name {
                return Some(c);
            }
            if let Some(f) = find_comment(&mut c.replies, name) {
                return Some(f);
            }
        }
    }
    None
}

fn find_more<'a>(nodes: &'a [Node], id: &str) -> Option<&'a rd_core::comments::More> {
    for n in nodes {
        match n {
            Node::More(m) if m.id == id => return Some(m),
            Node::Comment(c) => {
                if let Some(m) = find_more(&c.replies, id) {
                    return Some(m);
                }
            }
            _ => {}
        }
    }
    None
}

/// A fresh reply goes first under its parent, or first in the thread when it answers the post
/// and `whole` (the post's whole thread, not one comment's). Whether it went in.
fn insert_reply(tree: &mut Vec<Node>, node: Node, whole: bool) -> bool {
    let parent = match &node {
        Node::Comment(c) => c.parent_id.clone(),
        Node::More(m) => m.parent_id.clone(),
    };
    if parent.starts_with("t3_") {
        if whole {
            tree.insert(0, node);
        }
        return whole;
    }
    match find_comment(tree, &parent) {
        Some(c) => {
            c.replies.insert(0, node);
            true
        }
        None => false,
    }
}

/// The saved account after the user saved `cfg`: a different client ID is a different app, so
/// its tokens and device ID start over; otherwise only the redirect URI and user agent change.
fn merge(old: Option<&Saved>, cfg: &ApiConfig) -> Saved {
    cfg.merged(old)
}

impl Rig<RdHost> for AppRig {
    fn split(&mut self) -> Split<'_, RdHost> {
        Split { mounter: &mut self.mounter, views: Views { store: &self.store, now_ms: self.now_ms, beneath: None }, measure: &self.measure }
    }
    fn deliver(&mut self, _to: MachineId, _msg: &RdMsg, _p: &CxParts<u32>, _fx: &mut Effects<'_, RdHost>) -> Handled {
        Handled::No
    }
    fn timer(&mut self, _o: MachineId, _id: TimerId, _p: &CxParts<u32>, _fx: &mut Effects<'_, RdHost>) {}
    fn app_fx(&mut self, from: MachineId, fx: RdFx, _p: &CxParts<u32>, _out: &mut Effects<'_, RdHost>) {
        self.listen(from);
        let now = self.now_ms;
        match fx {
            RdFx::Toast(m) => self.store.toast(m, now),
            RdFx::SetField(f, v) => {
                self.store.draft.set(f, v);
                self.store.errors.retain(|e| e.field != f.key());
                // First run: the client ID typed with the remote is all it takes (the other two
                // have defaults), so it is saved without looking for "Save and connect".
                if f == Field::ClientId && !self.store.configured() && !self.store.draft.client_id.trim().is_empty() {
                    self.save_api(false);
                }
            }
            RdFx::SaveApi => self.save_api(false),
            RdFx::PhoneStart => {
                if self.phone.is_none() {
                    self.phone_from = Some(from);
                    self.open_phone();
                }
            }
            RdFx::PhoneStop => self.close_phone(),
            RdFx::TypePhoneStart { target, text } => self.open_type_phone(target, text),
            RdFx::TypePhoneStop => self.close_type_phone(),
            RdFx::LoadFeed { key, reload } => {
                if let Some(f) = self.store.feeds.get_mut(&key) {
                    f.used = now;
                }
                let have = self.store.feeds.get(&key).is_some_and(|f| !f.ids.is_empty() || f.loading);
                if reload || !have {
                    self.load_feed(from, key, false);
                }
            }
            RdFx::MoreFeed(key) => self.load_feed(from, key, true),
            RdFx::LoadThread { id, sort, reload } => self.load_thread(from, id, sort, reload),
            RdFx::RefreshThread { id } => self.refresh_thread(from, id),
            RdFx::PrefetchThread { id } => self.prefetch_thread(from, id),
            RdFx::MarkSeen { id, at, comments } => {
                self.store.seen.visit(&id, crate::seen::Visit { at, comments });
                self.sync.opened.visit(&id, crate::seen::Visit { at, comments });
                self.seen_dirty = true;
                if let Some(p) = self.store.posts.get_mut(&id) {
                    p.new_comments = 0;
                    // Kept with the comments it has now.
                    crate::history::save(&p.post);
                }
                for f in self.store.feeds.values_mut().filter(|f| f.ids.contains(&id)) {
                    f.gen = f.gen.wrapping_add(1);
                }
            }
            RdFx::MoreComments { post, more_id } => self.more_comments(from, post, more_id),
            RdFx::NextNew { post, name } => self.store.next_new = (self.store.next_new.0.wrapping_add(1), post, name),
            RdFx::ToggleComment { post, name } => {
                if let Some(st) = self.store.threads.get_mut(&post) {
                    if !st.toggled.remove(&name) {
                        st.toggled.insert(name);
                    }
                    st.gen = st.gen.wrapping_add(1);
                }
            }
            RdFx::ResolveImgur(id) => self.resolve_imgur(from, &id),
            RdFx::LoadAbout(sub) => self.load_about(from, sub),
            RdFx::LoadMultis => self.load_multis(from),
            RdFx::LoadSubInfo { sub, reload } => self.load_sub_info(from, sub, reload),
            RdFx::LoadProfile { name, reload } => self.load_profile(from, name, reload),
            RdFx::LoadUserItems { key, reload } => {
                let have = self.store.user_pages.get(&key).is_some_and(|p| !p.items.is_empty() || p.loading);
                if reload || !have {
                    self.load_user_items(from, key, false);
                }
            }
            RdFx::MoreUserItems(key) => self.load_user_items(from, key, true),
            RdFx::LoadSubs { mine } => self.load_subs(from, mine),
            RdFx::SearchSubs(q) => self.search_subs(from, q),
            RdFx::Vote { fullname, dir } => self.vote(from, fullname, dir),
            RdFx::Save { fullname, on } => self.save_thing(from, fullname, on),
            RdFx::Hide { id } => {
                if self.need_sign_in() {
                    return;
                }
                let places = self.store.hide_post(&id);
                let (undo_id, undo_places) = (id.clone(), places.clone());
                let undo: Settle = Box::new(move |s, ok| {
                    if !ok {
                        s.unhide(&undo_id, &undo_places)
                    }
                });
                self.action(from, listing::hide(&format!("t3_{id}"), true), Some(undo), None);
                self.store.hidden = Some(HiddenPost { id, places, until_ms: now.wrapping_add(HIDE_UNDO_MS) });
                self.store.toast_for("Hidden \u{b7} Yellow: undo", now, HIDE_UNDO_MS);
            }
            RdFx::UndoHide => {
                if let Some(h) = self.store.hidden.take() {
                    self.store.unhide(&h.id, &h.places);
                    self.action(from, listing::hide(&format!("t3_{}", h.id), false), None, Some("Shown again".into()));
                }
            }
            RdFx::Subscribe { sub, on } => {
                if self.need_sign_in() {
                    return;
                }
                let key = sub.to_ascii_lowercase();
                if let Some(a) = self.store.about.get_mut(&key) {
                    a.subscribed = on;
                }
                let settle: Settle = Box::new(move |s, ok| match (ok, on) {
                    (false, _) => {
                        if let Some(a) = s.about.get_mut(&key) {
                            a.subscribed = !on;
                        }
                    }
                    // The Joined list: loads again with the new one, or goes without the one left.
                    (true, true) => s.subs_mine = Default::default(),
                    (true, false) => {
                        s.subs_mine.items.retain(|x| !x.display_name.eq_ignore_ascii_case(&key));
                        s.subs_mine.gen = s.subs_mine.gen.wrapping_add(1);
                    }
                });
                self.action(from, listing::subscribe(&sub, on), Some(settle), Some(if on { format!("Joined r/{sub}") } else { format!("Left r/{sub}") }));
            }
            RdFx::Reply { parent, post, text } => self.reply(from, parent, post, text),
            RdFx::SetDraft { parent, text } => self.store.set_draft(parent, text),
            RdFx::MarkRead(id) => {
                if self.store.read.add(&id) {
                    self.read_dirty = true;
                    self.sync.opened.read(&id, crate::sync::now_ms() / 1000);
                }
                if let Some(p) = self.store.posts.get(&id) {
                    crate::history::save(&p.post);
                }
            }
            RdFx::SetPref(key, value) => {
                if key == "nsfw" && value == "show" && !self.store.prefs.adult_ok {
                    self.store.prefs.adult_ok = true;
                }
                self.store.prefs.set(key, &value);
                store::store_prefs(&self.store.prefs);
                self.apply_prefs();
                // Text sizes changed: cached layouts are for the old ones.
                self.store.bump();
                for f in self.store.feeds.values_mut() {
                    f.gen = f.gen.wrapping_add(1);
                }
            }
            RdFx::EditPrefs(f, arg) => {
                f(&mut self.store.prefs, &arg);
                store::store_prefs(&self.store.prefs);
                for fd in self.store.feeds.values_mut() {
                    fd.gen = fd.gen.wrapping_add(1);
                }
                self.store.bump();
            }
            RdFx::SyncShown => {
                self.listen(from);
                self.sync.refresh();
            }
            RdFx::SyncStart(first) => self.sync.start(&mut self.store, first),
            RdFx::SyncStop => self.sync.stop(),
            RdFx::SyncDisconnect => {
                self.listen(from);
                self.sync.disconnect();
            }
            RdFx::SyncConfirm(merge) => self.sync.confirm(&mut self.store.prefs, merge),
            RdFx::SyncDecline => {
                if let Some(c) = self.sync.connecting() {
                    c.decline();
                }
            }
            RdFx::SyncUseRestored => match self.sync.connecting() {
                Some(c) => c.accept_restored(),
                None => self.sync.confirm_restored(),
            },
            RdFx::RemoveDevice(key) => {
                if let (Some(app), None) = (self.sync.app(), self.store.removing) {
                    self.store.removing = Some(key);
                    self.store.not_removed = None;
                    self.spawn(from, "remove", move || Work::Removed(key, crate::devices::remove(&app, &key).map_err(|e| e.to_string())));
                    self.store.bump();
                }
            }
            RdFx::ShowSheet => {
                if !matches!(self.store.sheet, crate::sync::Making::Waiting) {
                    let sheet = self.sync.app().and_then(|app| crate::sync::present_sheet(&app));
                    self.store.sheet = sheet.map_or(crate::sync::Making::No, crate::sync::Making::Made);
                    self.store.bump();
                }
            }
            RdFx::MakeSheet => {
                // Two at once would leave one on the screen that does not work.
                if let (Some(app), false) = (self.sync.app(), matches!(self.store.sheet, crate::sync::Making::Waiting)) {
                    self.store.sheet = crate::sync::Making::Waiting;
                    self.spawn(from, "sheet", move || Work::Sheet(crate::sync::make_sheet(&app)));
                    self.store.bump();
                }
            }
            RdFx::ForgetSheet => {
                // The page asks for it again next time.
                if !matches!(self.store.sheet, crate::sync::Making::Waiting) {
                    self.store.sheet = Default::default();
                }
            }
            RdFx::LoadEarlier => {
                self.store.earlier = None;
                match self.sync.app() {
                    Some(app) => self.spawn(from, "earlier", move || Work::Earlier(crate::earlier::load(&app).map_err(|e| e.to_string()))),
                    None => self.store.earlier = Some(Vec::new()),
                }
            }
            RdFx::RestoreEarlier(point, keys) => {
                let restored = self.sync.app().map(|app| app.restore(point, &keys));
                let said = match restored {
                    Some(Ok(n)) => crate::i18n::tr("Restored: {}").replace("{}", &n.to_string()),
                    Some(Err(e)) => format!("{} {e}", crate::i18n::tr("This could not be restored:")),
                    None => return,
                };
                self.store.toast(said, self.now_ms);
            }
            RdFx::VisitSub(sub) => {
                if self.store.prefs.remember_sub(&sub) {
                    store::store_prefs(&self.store.prefs);
                    self.store.bump();
                }
            }
            RdFx::KeepPlace(key, place) => self.store.keep_place(key, place),
            RdFx::LoadArticle(url, fresh) => {
                let state = self.store.reading(&url).map(|r| &r.state);
                let busy = matches!(state, Some(store::ArticleState::Loading)) || (!fresh && matches!(state, Some(store::ArticleState::Ready(_))));
                if !busy {
                    self.store.set_article(url.clone(), store::ArticleState::Loading);
                    self.spawn(from, "reader", move || {
                        let result = rd_core::article::load(&url, "", None).map_err(|e| e.to_string());
                        Work::Article { url, result }
                    });
                }
            }
            RdFx::KeepReadAt(url, scroll) => self.store.keep_read_at(&url, scroll),
            RdFx::Typed(t, text) => self.typed(from, t, text),
            RdFx::SignInStart => {
                self.signin_from = Some(from);
                self.listen(from);
                self.signin_start();
            }
            RdFx::SignInStop => self.signin_stop(),
            RdFx::SignInOnTv => self.signin_on_tv(from),
            RdFx::SignOut => {
                self.sign_out(true);
                self.store.toast("Signed out", now);
            }
            RdFx::SwitchAccount(name) => self.switch_account(&name),
            RdFx::RemoveAccount(name) => self.remove_account(&name),
            RdFx::LoadInbox => self.load_inbox(from),
            RdFx::Play { url, looping } => {
                self.player.set_quality_cap(crate::player::quality_cap(self.store.prefs.get("video_quality")));
                self.player.start(url, looping);
                self.store.play = self.player.status.lock().unwrap().clone();
            }
            RdFx::StopVideo => {
                self.player.stop();
                self.store.play = Default::default();
            }
            RdFx::PauseVideo => self.player.toggle_pause(),
            RdFx::SeekVideo(d) => self.player.seek_by(d),
            RdFx::VideoControl(c) => self.player.control(c),
            RdFx::MuteVideo(on) => self.player.set_muted(on),
            RdFx::OpenShare(url) => {
                self.store.toast("Opening the shared link\u{2026}", now);
                self.spawn(from, "share", move || {
                    use rd_core::listing::RedditLink;
                    Work::Navigate(resolve_share(&url).map(|l| match l {
                        RedditLink::Sub(s) => RdArg::Feed(Feed::Sub(s)),
                        RedditLink::User(u) => RdArg::Profile(u),
                        RedditLink::Custom { owner, name } => RdArg::Feed(Feed::Custom { owner, name }),
                        RedditLink::Post(id, c) => RdArg::Post { id, comment: c },
                        RedditLink::Share(_) => RdArg::Link { url: url.clone(), post: None },
                    }))
                });
            }
            RdFx::OpenYouTube(id) => {
                self.store.toast("Opening the video in ytnative…", now);
                self.spawn(from, "youtube", move || match crate::player::launch_youtube(&id) {
                    Ok(_) => Work::Action { settle: None, error: None, ok_toast: None },
                    Err(e) => {
                        crate::log(&format!("youtube: {e}"));
                        Work::Action {
                            settle: None,
                            error: Some("Install ytnative (or LG's YouTube app) to play YouTube videos here. Full screen shows a QR code for a phone.".into()),
                            ok_toast: None,
                        }
                    }
                });
            }
            RdFx::OpenBrowser(url) => {
                self.store.toast("Opening the link in the browser…", now);
                self.spawn(from, "browser", move || match crate::player::launch_browser(&url) {
                    Ok(()) => Work::Action { settle: None, error: None, ok_toast: None },
                    Err(e) => {
                        crate::log(&format!("browser: {e}"));
                        Work::Action { settle: None, error: Some("The TV's browser did not open. Scan the code to open the link on a phone.".into()), ok_toast: None }
                    }
                });
            }
            RdFx::ClearReadHistory => {
                self.store.read = Default::default();
                store::store_read(&self.store.read);
                self.sync.clear_read();
                crate::history::clear();
                self.store.feeds.retain(|k, _| k.feed != Feed::History);
                self.store.toast("Read history cleared", now);
            }
        }
        self.store.bump();
        plx_machine::present::wake_from_worker();
    }
    fn log(&mut self, line: &str) {
        plx_base::eventlog::log(line)
    }
    fn prepare(&mut self, b: &mut Budget, present: &mut Present) {
        crate::images::prepare(b, present);
    }
    fn ls2_pump(&mut self) {
        crate::wl::ls2_pump()
    }
    fn opaque_route(&mut self, _video: bool) {}
    fn clear_opaque_region(&mut self) {
        crate::wl::clear_opaque_region()
    }
    fn now_us(&self) -> u64 {
        crate::now_us()
    }
    fn back_at_root(&mut self) {
        plx_platform::tv::home::go_home()
    }
}

/// Whether feed `f` has posts loaded (used by screens deciding to ask).
pub fn feed_loaded(f: Option<&FeedState>) -> bool {
    f.is_some_and(|f| !f.ids.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signin_state_must_match() {
        assert!(super::check_signin_state("myapp://cb?state=abc&code=x", "abc").is_ok());
        assert!(super::check_signin_state("myapp://cb?state=abc.192.168.1.2%3A8091&code=x", "abc").is_ok());
        assert!(super::check_signin_state("myapp://cb?state=old&code=x", "abc").is_err());
        assert!(super::check_signin_state("justacode", "abc").is_ok());
        let v = super::signin_validator("abc".into());
        let one = |t: &str| rd_phone::Values::from([("callback".to_string(), t.to_string())]);
        assert!(v(&one("http://tv/?state=abc&code=x")).is_ok());
        assert!(v(&one("http://tv/?state=zzz&code=x")).is_err());
        assert!(v(&one("")).is_err());
    }

    #[test]
    fn saving_keeps_tokens_unless_the_client_id_changes() {
        let a = ApiConfig::from_fields("abcdefghijklmn", "", "").unwrap();
        let mut old = Saved::from_config(&a);
        old.refresh_token = Some("RT".into());
        let ua = ApiConfig::from_fields("abcdefghijklmn", "", "webos:x.y:v1 (by /u/me)").unwrap();
        let m = merge(Some(&old), &ua);
        assert_eq!((m.refresh_token.as_deref(), m.device_id.as_str()), (Some("RT"), old.device_id.as_str()));
        assert_eq!(m.user_agent.as_deref(), Some("webos:x.y:v1 (by /u/me)"));
        let other = ApiConfig::from_fields("zyxwvutsrqponm", "", "").unwrap();
        let m = merge(Some(&old), &other);
        assert_eq!(m.refresh_token, None);
        assert_ne!(m.device_id, old.device_id);
    }

    #[test]
    fn a_linked_comment_shows_and_replies_land_in_the_threads_that_hold_their_parent() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../../rd-core/tests/fixtures/thread.json")).unwrap();
        let tree = comments::parse_thread(&v).unwrap().comments;
        // c1 starts collapsed by the settings: a link to c3, under it, opens it.
        let mut toggled: HashSet<String> = ["t1_c1".to_string()].into();
        assert!(open_path(&tree, "t1_c3", &mut toggled));
        assert!(!toggled.contains("t1_c1"));
        assert!(!open_path(&tree, "t1_zz", &mut toggled));
        // c4 is collapsed by Reddit itself: its link flips it open.
        assert!(open_path(&tree, "t1_c4", &mut toggled) && toggled.contains("t1_c4"));
        let reply = |parent: &str| {
            let things = serde_json::json!({"json": {"data": {"things": [{"kind": "t1", "data": {"id": "r", "name": "t1_r", "parent_id": parent}}]}}});
            comments::parse_morechildren(&things).unwrap().remove(0)
        };
        let (mut whole, mut one) = (tree.clone(), tree.clone());
        assert!(insert_reply(&mut whole, reply("t3_1abc001"), true) && whole.len() == tree.len() + 1);
        assert!(!insert_reply(&mut one, reply("t3_1abc001"), false));
        assert!(insert_reply(&mut one, reply("t1_c2"), false) && find_comment(&mut one, "t1_r").is_some());
    }

    #[test]
    fn missing_places_read_plainly() {
        // (Another test switches the language for a moment: check the substance, not the words.)
        let gone = missing_place(rd_core::RdError::NotFound("/r/nosuchsub/about".into()), "r/nosuchsub");
        assert!(gone.contains("r/nosuchsub") && !gone.contains("/about"), "{gone}");
        let search = missing_place(rd_core::RdError::Parse("expected a subreddit".into()), "r/x");
        assert!(search.contains("r/x") && !search.contains("expected"), "{search}");
        let other = missing_place(rd_core::RdError::RateLimited { reset_secs: 30 }, "u/bob");
        assert_eq!(other, crate::errors::plain(&rd_core::RdError::RateLimited { reset_secs: 30 }));
        // No network reads plainly too, without the request's address.
        let net = missing_place(rd_core::RdError::Network("error sending request for url (https://oauth.reddit.com/user/bob/about)".into()), "u/bob");
        assert!(!net.contains("oauth.reddit.com"), "{net}");
    }

    #[test]
    fn vote_deltas() {
        assert_eq!(score_delta(None, Some(true)), 1);
        assert_eq!(score_delta(Some(true), Some(false)), -2);
        assert_eq!(score_delta(Some(false), None), 1);
    }
}
