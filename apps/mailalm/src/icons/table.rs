//! The icons of the validated mockups ("MailALM mockups"), copied from their icon tables: each
//! variant names the icon as the mockups do, and its path is theirs (24 x 24 box, drawn with a line).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// `alert` in the mockups.
    Alert,
    /// `archive` in the mockups.
    Archive,
    /// `back` in the mockups.
    Back,
    /// `ban` in the mockups.
    Ban,
    /// `bell` in the mockups.
    Bell,
    /// `book` in the mockups.
    Book,
    /// `cal` in the mockups.
    Calendar,
    /// `check` in the mockups.
    Check,
    /// `checkCircle` in the mockups.
    CheckCircle,
    /// `chev` in the mockups.
    ChevronDown,
    /// `chevL` in the mockups.
    ChevronLeft,
    /// `chevR` in the mockups.
    ChevronRight,
    /// `clip` in the mockups.
    Clip,
    /// `clock` in the mockups.
    Clock,
    /// `close` in the mockups.
    Close,
    /// `cloud` in the mockups.
    Cloud,
    /// `cross` in the mockups.
    CrossCircle,
    /// `dots` in the mockups.
    More,
    /// `download` in the mockups.
    Download,
    /// `external` in the mockups.
    External,
    /// `eye` in the mockups.
    Eye,
    /// `file` in the mockups.
    File,
    /// `flag` in the mockups.
    Flag,
    /// `folder` in the mockups.
    Folder,
    /// `forward` in the mockups.
    Forward,
    /// `globe` in the mockups.
    Globe,
    /// `guide` in the mockups.
    Guide,
    /// `help` in the mockups.
    Help,
    /// `image` in the mockups.
    Image,
    /// `inbox` in the mockups.
    Inbox,
    /// `info` in the mockups.
    Info,
    /// `link` in the mockups.
    Link,
    /// `list` in the mockups.
    List,
    /// `local` in the mockups.
    Local,
    /// `lock` in the mockups.
    Lock,
    /// `mail` in the mockups.
    Mail,
    /// `maximize` in the mockups.
    Maximize,
    /// `minimize` in the mockups.
    Minimize,
    /// `olist` in the mockups.
    OrderedList,
    /// `pc` in the mockups.
    Computer,
    /// `pin` in the mockups.
    Pin,
    /// `plug` in the mockups.
    Plug,
    /// `plus` in the mockups.
    Plus,
    /// `refresh` in the mockups.
    Refresh,
    /// `repeat` in the mockups (a series, in the calendar's blocks).
    Repeat,
    /// `reply` in the mockups.
    Reply,
    /// `replyAll` in the mockups.
    ReplyAll,
    /// `rules` in the mockups.
    Rules,
    /// `search` in the mockups.
    Search,
    /// `send` in the mockups.
    Send,
    /// `shield` in the mockups.
    Shield,
    /// `shieldCheck` in the mockups.
    ShieldCheck,
    /// `sign` in the mockups.
    Signature,
    /// `sliders` in the mockups.
    Sliders,
    /// `spell` in the mockups.
    Spelling,
    /// `swap` in the mockups.
    Swap,
    /// `table` in the mockups.
    Table,
    /// `tag` in the mockups.
    Tag,
    /// `tasks` in the mockups.
    Tasks,
    /// `template` in the mockups.
    Template,
    /// `trash` in the mockups.
    Trash,
    /// `unsub` in the mockups.
    Unsubscribe,
    /// `user` in the mockups.
    User,
    /// `users` in the mockups.
    Users,
    /// `video` in the mockups.
    Video,
}

impl Icon {
    /// Every icon (for the tests).
    pub const ALL: [Icon; 65] = [
        Icon::Alert,
        Icon::Archive,
        Icon::Back,
        Icon::Ban,
        Icon::Bell,
        Icon::Book,
        Icon::Calendar,
        Icon::Check,
        Icon::CheckCircle,
        Icon::ChevronDown,
        Icon::ChevronLeft,
        Icon::ChevronRight,
        Icon::Clip,
        Icon::Clock,
        Icon::Close,
        Icon::Cloud,
        Icon::CrossCircle,
        Icon::More,
        Icon::Download,
        Icon::External,
        Icon::Eye,
        Icon::File,
        Icon::Flag,
        Icon::Folder,
        Icon::Forward,
        Icon::Globe,
        Icon::Guide,
        Icon::Help,
        Icon::Image,
        Icon::Inbox,
        Icon::Info,
        Icon::Link,
        Icon::List,
        Icon::Local,
        Icon::Lock,
        Icon::Mail,
        Icon::Maximize,
        Icon::Minimize,
        Icon::OrderedList,
        Icon::Computer,
        Icon::Pin,
        Icon::Plug,
        Icon::Plus,
        Icon::Refresh,
        Icon::Repeat,
        Icon::Reply,
        Icon::ReplyAll,
        Icon::Rules,
        Icon::Search,
        Icon::Send,
        Icon::Shield,
        Icon::ShieldCheck,
        Icon::Signature,
        Icon::Sliders,
        Icon::Spelling,
        Icon::Swap,
        Icon::Table,
        Icon::Tag,
        Icon::Tasks,
        Icon::Template,
        Icon::Trash,
        Icon::Unsubscribe,
        Icon::User,
        Icon::Users,
        Icon::Video,
    ];

    /// Its SVG path, in a 24 x 24 box, as the mockups draw it.
    pub fn path(self) -> &'static str {
        match self {
            Icon::Alert => "M12 3L2 21h20zM12 10v4M12 17.5v.5",
            Icon::Archive => "M3 4h18v5H3zM4 9v10a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9M10 13h4",
            Icon::Back => "M19 12H5M11 6l-6 6 6 6",
            Icon::Ban => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M5.7 5.7l12.6 12.6",
            Icon::Bell => "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10 21h4",
            Icon::Book => "M4 5a2 2 0 0 1 2-2h13v16H6a2 2 0 0 0-2 2zM4 21V5",
            Icon::Calendar => "M5 4h14a2 2 0 0 1 2 2v13a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM16 2v4M8 2v4M3 10h18",
            Icon::Check => "M5 12l5 5 9-10",
            Icon::CheckCircle => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M8 12l3 3 5-6",
            Icon::ChevronDown => "M6 9l6 6 6-6",
            Icon::ChevronLeft => "M15 6l-6 6 6 6",
            Icon::ChevronRight => "M9 6l6 6-6 6",
            Icon::Clip => "M21 11l-9 9a5 5 0 0 1-7-7l9-9a3.5 3.5 0 0 1 5 5l-9 9a2 2 0 0 1-3-3l8-8",
            Icon::Clock => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M12 7v5l3 2",
            Icon::Close => "M6 6l12 12M18 6L6 18",
            Icon::Cloud => "M7 18a5 5 0 1 1 1-9.9A6 6 0 0 1 19.5 10 4 4 0 0 1 18 18z",
            Icon::CrossCircle => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M9 9l6 6M15 9l-6 6",
            Icon::More => "M5 12h.01M12 12h.01M19 12h.01",
            Icon::Download => "M12 3v12M7 10l5 5 5-5M4 21h16",
            Icon::External => "M14 4h6v6M20 4l-9 9M18 14v6H4V6h6",
            Icon::Eye => "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6",
            Icon::File => "M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9zM14 3v6h6",
            Icon::Flag => "M4 22V4M4 4h13l-2 4 2 4H4",
            Icon::Folder => "M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
            Icon::Forward => "M15 14l5-5-5-5M4 20v-7a4 4 0 0 1 4-4h12",
            Icon::Globe => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18",
            Icon::Guide => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M9.5 9a2.5 2.5 0 0 1 5 0c0 2-2.5 2-2.5 4M12 17h.01",
            Icon::Help => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M9.5 9a2.5 2.5 0 0 1 5 0c0 2-2.5 2-2.5 4M12 17h.01",
            Icon::Image => "M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l5-5 4 4 2-2 5 5M15 8h.01",
            Icon::Inbox => "M22 12h-6l-2 3h-4l-2-3H2M5.5 5h13L22 12v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-6z",
            Icon::Info => "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M12 11v6M12 7.5v.5",
            Icon::Link => "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
            Icon::List => "M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01",
            Icon::Local => "M3 5h18v11H3zM8 20h8M12 16v4",
            Icon::Lock => "M6 11h12a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-6a2 2 0 0 1 2-2zM8 11V7a4 4 0 0 1 8 0v4",
            Icon::Mail => "M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM3 7l9 6 9-6",
            Icon::Maximize => "M5 5h14v14H5z",
            Icon::Minimize => "M5 12h14",
            Icon::OrderedList => "M10 6h10M10 12h10M10 18h10M4 4v4M3 18h3l-3 3h3",
            Icon::Computer => "M3 5h18v11H3zM8 20h8M12 16v4",
            Icon::Pin => "M12 22s7-7 7-12a7 7 0 0 0-14 0c0 5 7 12 7 12zM12 7.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5",
            Icon::Plug => "M9 2v6M15 2v6M6 8h12v4a6 6 0 0 1-12 0zM12 18v4",
            Icon::Plus => "M12 5v14M5 12h14",
            Icon::Refresh => "M20 11a8 8 0 0 0-14.7-4.3L4 8M4 4v4h4M4 13a8 8 0 0 0 14.7 4.3L20 16M20 20v-4h-4",
            Icon::Repeat => "M17 2l4 4-4 4M3 11V9a3 3 0 0 1 3-3h15M7 22l-4-4 4-4M21 13v2a3 3 0 0 1-3 3H3",
            Icon::Reply => "M9 14L4 9l5-5M20 20v-7a4 4 0 0 0-4-4H4",
            Icon::ReplyAll => "M7 14L2 9l5-5M12 14L7 9l5-5M22 20v-7a4 4 0 0 0-4-4H7",
            Icon::Rules => "M4 6h16M4 12h10M4 18h6M17 15l3 3-3 3",
            Icon::Search => "M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14M20 20l-3.5-3.5",
            Icon::Send => "M22 2 11 13M22 2l-7 20-4-9-9-4z",
            Icon::Shield => "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z",
            Icon::ShieldCheck => "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10zM9 12l2 2 4-4",
            Icon::Signature => "M3 17c3-1 4-8 7-8s1 7 4 7 3-3 5-3M3 21h18",
            Icon::Sliders => "M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12M20 18h0M16 4v4M10 10v4M18 16v4",
            Icon::Spelling => "M4 16l4-12 4 12M5.5 12h5M14 15l3 3 5-6",
            Icon::Swap => "M4 8h13l-3-3M20 16H7l3 3",
            Icon::Table => "M4 4h16v16H4zM4 10h16M4 15h16M10 4v16",
            Icon::Tag => "M3 12V4h8l10 10-8 8zM7.5 7.5h.01",
            Icon::Tasks => "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 12l3 3 5-6",
            Icon::Template => "M4 4h16v6H4zM4 14h7v6H4zM15 14h5v6h-5z",
            Icon::Trash => "M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14",
            Icon::Unsubscribe => "M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM9 12h6",
            Icon::User => "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8M4 21a8 8 0 0 1 16 0",
            Icon::Users => "M9 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8M2 21a7 7 0 0 1 14 0M17 4a4 4 0 0 1 0 8M22 21a6 6 0 0 0-4-5.6",
            Icon::Video => "M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2zM16 10l6-3v10l-6-3",
        }
    }
}
