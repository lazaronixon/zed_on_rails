//! What the view designer's inspector offers to set: the attributes of HTML
//! elements, the options of Rails helpers and the properties of CSS, each
//! with the kind of value it takes.

/// The kind of value a property takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Text: an attribute's value, or a helper option's string.
    Text,
    /// Ruby, written as it's typed, such as a path helper or a symbol.
    Ruby,
    /// On or off: an HTML attribute that's there or not, or a helper option
    /// set to `true`.
    Flag,
    /// Text that's usually one of these values.
    Choice(&'static [&'static str]),
    /// Ruby that's usually one of these values, such as `:delete`.
    RubyChoice(&'static [&'static str]),
}

impl Kind {
    /// Whether the value is written as a Ruby string in a helper's options.
    pub(crate) fn is_text(self) -> bool {
        matches!(self, Kind::Text | Kind::Choice(_))
    }

    pub(crate) fn choices(self) -> &'static [&'static str] {
        match self {
            Kind::Choice(choices) | Kind::RubyChoice(choices) => choices,
            _ => &[],
        }
    }
}

/// A property the inspector lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Def {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
}

// These are macros rather than functions so the lists written with them in
// `match` arms are `'static`: a struct literal is promoted to a constant,
// a function call isn't.
macro_rules! text {
    ($name:literal) => {
        Def {
            name: $name,
            kind: Kind::Text,
        }
    };
}

macro_rules! ruby {
    ($name:literal) => {
        Def {
            name: $name,
            kind: Kind::Ruby,
        }
    };
}

macro_rules! flag {
    ($name:literal) => {
        Def {
            name: $name,
            kind: Kind::Flag,
        }
    };
}

macro_rules! choice {
    ($name:literal, $choices:expr $(,)?) => {
        Def {
            name: $name,
            kind: Kind::Choice($choices),
        }
    };
}

macro_rules! ruby_choice {
    ($name:literal, $choices:expr $(,)?) => {
        Def {
            name: $name,
            kind: Kind::RubyChoice($choices),
        }
    };
}

// Shared values

const BOOLEAN: &[&str] = &["true", "false"];
const TARGETS: &[&str] = &["_blank", "_self", "_parent", "_top"];
const LOADING: &[&str] = &["lazy", "eager"];
const DECODING: &[&str] = &["async", "sync", "auto"];
const PRIORITY: &[&str] = &["high", "low", "auto"];
const CROSS_ORIGIN: &[&str] = &["anonymous", "use-credentials"];
const REFERRER_POLICY: &[&str] = &[
    "no-referrer",
    "no-referrer-when-downgrade",
    "origin",
    "origin-when-cross-origin",
    "same-origin",
    "strict-origin",
    "strict-origin-when-cross-origin",
    "unsafe-url",
];
const LINK_RELATIONS: &[&str] = &[
    "noopener",
    "noreferrer",
    "nofollow",
    "external",
    "alternate",
    "author",
    "bookmark",
    "help",
    "license",
    "next",
    "prev",
    "tag",
];
const AUTOCOMPLETE: &[&str] = &[
    "on",
    "off",
    "name",
    "given-name",
    "family-name",
    "email",
    "username",
    "current-password",
    "new-password",
    "one-time-code",
    "tel",
    "url",
    "organization",
    "street-address",
    "address-line1",
    "address-level2",
    "postal-code",
    "country",
    "bday",
    "cc-number",
];
const INPUT_MODES: &[&str] = &[
    "none", "text", "decimal", "numeric", "tel", "search", "email", "url",
];
const INPUT_TYPES: &[&str] = &[
    "text",
    "email",
    "password",
    "number",
    "tel",
    "url",
    "search",
    "date",
    "time",
    "datetime-local",
    "month",
    "week",
    "color",
    "range",
    "checkbox",
    "radio",
    "file",
    "hidden",
    "submit",
    "reset",
    "button",
    "image",
];
const BUTTON_TYPES: &[&str] = &["button", "submit", "reset"];
const FORM_METHODS: &[&str] = &["get", "post", "dialog"];
const ENCODINGS: &[&str] = &[
    "application/x-www-form-urlencoded",
    "multipart/form-data",
    "text/plain",
];
const PRELOAD: &[&str] = &["none", "metadata", "auto"];
const RUBY_METHODS: &[&str] = &[":get", ":post", ":patch", ":put", ":delete"];

// HTML

/// The attributes every element takes, besides `id` and `class`.
pub(crate) const GLOBAL_ATTRIBUTES: &[Def] = &[
    text!("title"),
    text!("lang"),
    choice!("dir", &["ltr", "rtl", "auto"]),
    flag!("hidden"),
    text!("tabindex"),
    text!("accesskey"),
    choice!("contenteditable", &["true", "false", "plaintext-only"]),
    choice!("draggable", BOOLEAN),
    choice!("spellcheck", BOOLEAN),
    choice!("translate", &["yes", "no"]),
    flag!("inert"),
    choice!("popover", &["auto", "manual", "hint"]),
    flag!("autofocus"),
    choice!(
        "autocapitalize",
        &["off", "none", "on", "sentences", "words", "characters"],
    ),
    choice!(
        "enterkeyhint",
        &["enter", "done", "go", "next", "previous", "search", "send"],
    ),
    choice!("inputmode", INPUT_MODES),
    text!("slot"),
    text!("nonce"),
];

/// The ARIA role and attributes, which tell assistive technology what an
/// element is.
pub(crate) const ACCESSIBILITY_ATTRIBUTES: &[Def] = &[
    choice!(
        "role",
        &[
            "alert",
            "banner",
            "button",
            "checkbox",
            "complementary",
            "contentinfo",
            "dialog",
            "form",
            "heading",
            "img",
            "link",
            "list",
            "listitem",
            "main",
            "menu",
            "menuitem",
            "navigation",
            "none",
            "presentation",
            "progressbar",
            "region",
            "search",
            "status",
            "switch",
            "tab",
            "tablist",
            "tabpanel",
            "tooltip",
        ],
    ),
    text!("aria-label"),
    text!("aria-labelledby"),
    text!("aria-describedby"),
    text!("aria-description"),
    text!("aria-controls"),
    text!("aria-owns"),
    text!("aria-errormessage"),
    choice!("aria-hidden", BOOLEAN),
    choice!("aria-expanded", BOOLEAN),
    choice!(
        "aria-current",
        &["page", "step", "location", "date", "time", "true", "false"],
    ),
    choice!("aria-live", &["off", "polite", "assertive"]),
    choice!("aria-atomic", BOOLEAN),
    choice!("aria-busy", BOOLEAN),
    choice!("aria-disabled", BOOLEAN),
    choice!("aria-readonly", BOOLEAN),
    choice!("aria-required", BOOLEAN),
    choice!("aria-invalid", &["true", "false", "grammar", "spelling"]),
    choice!("aria-pressed", &["true", "false", "mixed"]),
    choice!("aria-checked", &["true", "false", "mixed"]),
    choice!("aria-selected", BOOLEAN),
    choice!(
        "aria-haspopup",
        &["true", "false", "menu", "listbox", "tree", "grid", "dialog"],
    ),
    choice!("aria-modal", BOOLEAN),
    choice!("aria-orientation", &["horizontal", "vertical"]),
    choice!("aria-sort", &["ascending", "descending", "none", "other"]),
    text!("aria-level"),
    text!("aria-valuenow"),
    text!("aria-valuemin"),
    text!("aria-valuemax"),
    text!("aria-valuetext"),
    text!("aria-placeholder"),
    text!("aria-keyshortcuts"),
    text!("aria-roledescription"),
];

/// The `data-*` attributes Turbo and Stimulus read.
pub(crate) const HOTWIRE_ATTRIBUTES: &[Def] = &[
    text!("data-controller"),
    text!("data-action"),
    choice!("data-turbo", BOOLEAN),
    choice!("data-turbo-frame", &["_top", "_self"]),
    choice!("data-turbo-action", &["advance", "replace"]),
    choice!(
        "data-turbo-method",
        &["get", "post", "patch", "put", "delete"]
    ),
    text!("data-turbo-confirm"),
    text!("data-turbo-submits-with"),
    flag!("data-turbo-stream"),
    choice!("data-turbo-prefetch", BOOLEAN),
    flag!("data-turbo-preload"),
    flag!("data-turbo-permanent"),
    flag!("data-turbo-temporary"),
    choice!("data-turbo-track", &["reload", "dynamic"]),
];

/// The attributes of an element of `tag` besides the global ones.
pub(crate) fn tag_attributes(tag: &str) -> &'static [Def] {
    match tag {
        "a" => &[
            text!("href"),
            choice!("target", TARGETS),
            choice!("rel", LINK_RELATIONS),
            text!("download"),
            text!("hreflang"),
            text!("type"),
            choice!("referrerpolicy", REFERRER_POLICY),
            text!("ping"),
        ],
        "area" => &[
            text!("href"),
            text!("alt"),
            text!("coords"),
            choice!("shape", &["rect", "circle", "poly", "default"]),
            choice!("target", TARGETS),
            text!("download"),
            choice!("rel", LINK_RELATIONS),
            choice!("referrerpolicy", REFERRER_POLICY),
        ],
        "audio" => &[
            text!("src"),
            flag!("controls"),
            flag!("autoplay"),
            flag!("loop"),
            flag!("muted"),
            choice!("preload", PRELOAD),
            choice!("crossorigin", CROSS_ORIGIN),
        ],
        "video" => &[
            text!("src"),
            text!("poster"),
            text!("width"),
            text!("height"),
            flag!("controls"),
            flag!("autoplay"),
            flag!("loop"),
            flag!("muted"),
            flag!("playsinline"),
            choice!("preload", PRELOAD),
            choice!("crossorigin", CROSS_ORIGIN),
        ],
        "base" => &[text!("href"), choice!("target", TARGETS)],
        "blockquote" | "q" => &[text!("cite")],
        "del" | "ins" => &[text!("cite"), text!("datetime")],
        "button" => &[
            choice!("type", BUTTON_TYPES),
            text!("name"),
            text!("value"),
            flag!("disabled"),
            text!("form"),
            text!("formaction"),
            choice!("formenctype", ENCODINGS),
            choice!("formmethod", FORM_METHODS),
            flag!("formnovalidate"),
            choice!("formtarget", TARGETS),
            text!("popovertarget"),
            choice!("popovertargetaction", &["show", "hide", "toggle"]),
        ],
        "canvas" => &[text!("width"), text!("height")],
        "col" | "colgroup" => &[text!("span")],
        "data" => &[text!("value")],
        "details" => &[flag!("open"), text!("name")],
        "dialog" => &[flag!("open")],
        "embed" => &[text!("src"), text!("type"), text!("width"), text!("height")],
        "fieldset" => &[flag!("disabled"), text!("form"), text!("name")],
        "form" => &[
            text!("action"),
            choice!("method", FORM_METHODS),
            choice!("enctype", ENCODINGS),
            choice!("target", TARGETS),
            choice!("autocomplete", &["on", "off"]),
            flag!("novalidate"),
            text!("name"),
            text!("accept-charset"),
            text!("rel"),
        ],
        "iframe" => &[
            text!("src"),
            text!("srcdoc"),
            text!("name"),
            text!("width"),
            text!("height"),
            text!("allow"),
            flag!("allowfullscreen"),
            choice!("loading", LOADING),
            choice!("referrerpolicy", REFERRER_POLICY),
            text!("sandbox"),
        ],
        "img" => &[
            text!("src"),
            text!("alt"),
            text!("width"),
            text!("height"),
            text!("srcset"),
            text!("sizes"),
            choice!("loading", LOADING),
            choice!("decoding", DECODING),
            choice!("fetchpriority", PRIORITY),
            choice!("crossorigin", CROSS_ORIGIN),
            choice!("referrerpolicy", REFERRER_POLICY),
            text!("usemap"),
            flag!("ismap"),
        ],
        "input" => &[
            choice!("type", INPUT_TYPES),
            text!("name"),
            text!("value"),
            text!("placeholder"),
            flag!("required"),
            flag!("disabled"),
            flag!("readonly"),
            flag!("checked"),
            choice!("autocomplete", AUTOCOMPLETE),
            text!("min"),
            text!("max"),
            text!("step"),
            text!("minlength"),
            text!("maxlength"),
            text!("pattern"),
            text!("size"),
            flag!("multiple"),
            text!("accept"),
            text!("list"),
            text!("form"),
            text!("dirname"),
            choice!("capture", &["user", "environment"]),
            text!("alt"),
            text!("src"),
            text!("width"),
            text!("height"),
            text!("formaction"),
            choice!("formmethod", FORM_METHODS),
            flag!("formnovalidate"),
            choice!("formtarget", TARGETS),
        ],
        "label" => &[text!("for")],
        "li" => &[text!("value")],
        "link" => &[
            choice!(
                "rel",
                &[
                    "stylesheet",
                    "icon",
                    "preload",
                    "prefetch",
                    "preconnect",
                    "dns-prefetch",
                    "modulepreload",
                    "manifest",
                    "alternate",
                    "canonical",
                ],
            ),
            text!("href"),
            choice!(
                "as",
                &["script", "style", "font", "image", "fetch", "document"],
            ),
            text!("type"),
            text!("media"),
            text!("sizes"),
            choice!("crossorigin", CROSS_ORIGIN),
            text!("integrity"),
            choice!("referrerpolicy", REFERRER_POLICY),
            text!("hreflang"),
            choice!("fetchpriority", PRIORITY),
            flag!("disabled"),
        ],
        "map" => &[text!("name")],
        "meta" => &[
            text!("name"),
            text!("content"),
            text!("charset"),
            choice!(
                "http-equiv",
                &[
                    "content-security-policy",
                    "content-type",
                    "default-style",
                    "refresh",
                    "x-ua-compatible",
                ],
            ),
            text!("media"),
        ],
        "meter" => &[
            text!("value"),
            text!("min"),
            text!("max"),
            text!("low"),
            text!("high"),
            text!("optimum"),
        ],
        "object" => &[
            text!("data"),
            text!("type"),
            text!("name"),
            text!("form"),
            text!("width"),
            text!("height"),
        ],
        "ol" => &[
            flag!("reversed"),
            text!("start"),
            choice!("type", &["1", "a", "A", "i", "I"]),
        ],
        "optgroup" => &[text!("label"), flag!("disabled")],
        "option" => &[
            text!("value"),
            text!("label"),
            flag!("selected"),
            flag!("disabled"),
        ],
        "output" => &[text!("for"), text!("form"), text!("name")],
        "progress" => &[text!("value"), text!("max")],
        "script" => &[
            text!("src"),
            choice!("type", &["module", "importmap", "text/javascript"]),
            flag!("async"),
            flag!("defer"),
            choice!("crossorigin", CROSS_ORIGIN),
            text!("integrity"),
            flag!("nomodule"),
            choice!("referrerpolicy", REFERRER_POLICY),
            choice!("fetchpriority", PRIORITY),
        ],
        "select" => &[
            text!("name"),
            flag!("required"),
            flag!("disabled"),
            flag!("multiple"),
            text!("size"),
            choice!("autocomplete", AUTOCOMPLETE),
            text!("form"),
        ],
        "slot" => &[text!("name")],
        "source" => &[
            text!("src"),
            text!("srcset"),
            text!("sizes"),
            text!("type"),
            text!("media"),
            text!("width"),
            text!("height"),
        ],
        "style" => &[text!("media")],
        "td" => &[text!("colspan"), text!("rowspan"), text!("headers")],
        "th" => &[
            text!("colspan"),
            text!("rowspan"),
            text!("headers"),
            choice!("scope", &["row", "col", "rowgroup", "colgroup"]),
            text!("abbr"),
        ],
        "template" => &[choice!("shadowrootmode", &["open", "closed"])],
        "textarea" => &[
            text!("name"),
            text!("placeholder"),
            text!("rows"),
            text!("cols"),
            flag!("required"),
            flag!("disabled"),
            flag!("readonly"),
            choice!("autocomplete", AUTOCOMPLETE),
            text!("minlength"),
            text!("maxlength"),
            choice!("wrap", &["soft", "hard"]),
            text!("form"),
            text!("dirname"),
        ],
        "time" => &[text!("datetime")],
        "track" => &[
            choice!(
                "kind",
                &[
                    "subtitles",
                    "captions",
                    "descriptions",
                    "chapters",
                    "metadata"
                ],
            ),
            text!("src"),
            text!("srclang"),
            text!("label"),
            flag!("default"),
        ],
        _ => &[],
    }
}

// Rails helpers

const FIELD_OPTIONS: &[Def] = &[
    text!("value"),
    text!("placeholder"),
    flag!("required"),
    flag!("autofocus"),
    flag!("readonly"),
    flag!("disabled"),
    choice!("autocomplete", AUTOCOMPLETE),
    text!("size"),
    text!("minlength"),
    text!("maxlength"),
    text!("pattern"),
    text!("list"),
    choice!("inputmode", INPUT_MODES),
    choice!("spellcheck", BOOLEAN),
];

const RANGE_FIELD_OPTIONS: &[Def] = &[
    text!("value"),
    text!("placeholder"),
    text!("min"),
    text!("max"),
    text!("step"),
    ruby!("in"),
    flag!("required"),
    flag!("autofocus"),
    flag!("readonly"),
    flag!("disabled"),
    choice!("autocomplete", AUTOCOMPLETE),
    text!("list"),
];

const TEXT_AREA_OPTIONS: &[Def] = &[
    text!("placeholder"),
    text!("rows"),
    text!("cols"),
    text!("size"),
    text!("minlength"),
    text!("maxlength"),
    flag!("required"),
    flag!("autofocus"),
    flag!("readonly"),
    flag!("disabled"),
    choice!("wrap", &["soft", "hard"]),
    choice!("spellcheck", BOOLEAN),
    flag!("escape"),
];

const FILE_FIELD_OPTIONS: &[Def] = &[
    text!("accept"),
    flag!("multiple"),
    flag!("direct_upload"),
    flag!("include_hidden"),
    flag!("required"),
    flag!("disabled"),
    choice!("capture", &["user", "environment"]),
];

const SUBMIT_OPTIONS: &[Def] = &[
    text!("name"),
    flag!("disabled"),
    text!("form"),
    text!("formaction"),
    choice!("formmethod", FORM_METHODS),
    flag!("formnovalidate"),
    choice!("formtarget", TARGETS),
];

const BUTTON_OPTIONS: &[Def] = &[
    choice!("type", BUTTON_TYPES),
    text!("name"),
    text!("value"),
    flag!("disabled"),
    text!("form"),
    text!("formaction"),
    choice!("formmethod", FORM_METHODS),
    flag!("formnovalidate"),
    choice!("formtarget", TARGETS),
];

const SELECT_OPTIONS: &[Def] = &[
    flag!("include_blank"),
    text!("prompt"),
    ruby!("selected"),
    ruby!("disabled"),
];

/// The options of the helper `name`, besides the HTML attributes of the tag
/// it makes.
pub(crate) fn helper_options(name: &str) -> &'static [Def] {
    match name {
        "link_to" => &[
            choice!("target", TARGETS),
            choice!("rel", LINK_RELATIONS),
            text!("download"),
            text!("hreflang"),
            text!("type"),
            choice!("referrerpolicy", REFERRER_POLICY),
        ],
        "mail_to" => &[
            text!("subject"),
            text!("body"),
            text!("cc"),
            text!("bcc"),
            text!("reply_to"),
        ],
        "button_to" => &[
            ruby_choice!("method", RUBY_METHODS),
            ruby!("params"),
            text!("form_class"),
            ruby!("form"),
            flag!("disabled"),
            choice!("type", BUTTON_TYPES),
            text!("name"),
            text!("value"),
        ],
        "image_tag" => &[
            text!("alt"),
            text!("size"),
            text!("width"),
            text!("height"),
            text!("srcset"),
            text!("sizes"),
            choice!("loading", LOADING),
            choice!("decoding", DECODING),
            choice!("fetchpriority", PRIORITY),
            choice!("crossorigin", CROSS_ORIGIN),
            choice!("referrerpolicy", REFERRER_POLICY),
            text!("usemap"),
        ],
        "form_with" => &[
            ruby!("model"),
            ruby!("scope"),
            ruby!("url"),
            ruby_choice!("method", RUBY_METHODS),
            ruby!("format"),
            flag!("local"),
            text!("namespace"),
            flag!("multipart"),
            ruby!("builder"),
            ruby!("authenticity_token"),
            flag!("skip_default_ids"),
            ruby!("html"),
            ruby!("data"),
        ],
        "form_for" => &[
            ruby!("url"),
            ruby_choice!("method", RUBY_METHODS),
            ruby!("as"),
            text!("namespace"),
            ruby!("format"),
            ruby!("builder"),
            ruby!("authenticity_token"),
            ruby!("html"),
        ],
        "fields_for" => &[
            ruby!("child_index"),
            flag!("include_id"),
            ruby!("index"),
            ruby!("builder"),
        ],
        "turbo_frame_tag" => &[
            ruby!("src"),
            choice!("loading", LOADING),
            choice!("target", &["_top", "_self"]),
            choice!("refresh", &["morph"]),
            flag!("autoscroll"),
            flag!("disabled"),
            choice!(
                "data-autoscroll-block",
                &["start", "center", "end", "nearest"],
            ),
        ],
        "content_tag" => &[flag!("escape")],
        "render" => &[
            text!("partial"),
            ruby!("locals"),
            ruby!("collection"),
            ruby!("as"),
            ruby!("object"),
            text!("layout"),
            text!("spacer_template"),
            ruby!("cached"),
            ruby!("formats"),
        ],
        "label" | "label_tag" => &[text!("for"), text!("value")],
        "text_field" | "email_field" | "password_field" | "telephone_field" | "phone_field"
        | "url_field" | "search_field" | "color_field" | "text_field_tag" | "email_field_tag"
        | "password_field_tag" | "search_field_tag" => FIELD_OPTIONS,
        "number_field"
        | "number_field_tag"
        | "date_field"
        | "date_field_tag"
        | "datetime_field"
        | "datetime_local_field"
        | "time_field" => RANGE_FIELD_OPTIONS,
        "file_field" => FILE_FIELD_OPTIONS,
        "text_area" | "textarea" | "text_area_tag" | "textarea_tag" => TEXT_AREA_OPTIONS,
        "rich_text_area" | "rich_textarea" => &[
            text!("placeholder"),
            flag!("required"),
            flag!("autofocus"),
            flag!("disabled"),
        ],
        "check_box" | "checkbox" | "check_box_tag" | "checkbox_tag" => &[
            flag!("checked"),
            flag!("disabled"),
            flag!("required"),
            flag!("include_hidden"),
        ],
        "radio_button" => &[flag!("checked"), flag!("disabled"), flag!("required")],
        "select" | "collection_select" => SELECT_OPTIONS,
        "select_tag" => &[
            flag!("include_blank"),
            text!("prompt"),
            flag!("multiple"),
            flag!("disabled"),
            flag!("required"),
            flag!("autofocus"),
        ],
        "submit" | "submit_tag" => SUBMIT_OPTIONS,
        "button" | "button_tag" => BUTTON_OPTIONS,
        _ => &[],
    }
}

/// Whether the helper `name` takes the HTML attributes of the tag it makes
/// among its options. A builder's `select` takes them in a hash of their
/// own, after its options, and `render` and `fields_for` make no tag.
pub(crate) fn helper_takes_attributes(name: &str) -> bool {
    !matches!(
        name,
        "render" | "fields_for" | "select" | "collection_select"
    )
}

// CSS

const ALIGNMENT: &[&str] = &[
    "stretch",
    "flex-start",
    "flex-end",
    "center",
    "baseline",
    "start",
    "end",
];
const DISTRIBUTION: &[&str] = &[
    "flex-start",
    "flex-end",
    "center",
    "space-between",
    "space-around",
    "space-evenly",
    "start",
    "end",
    "stretch",
];
const OVERFLOW: &[&str] = &["visible", "hidden", "clip", "scroll", "auto"];
// The values below are Tailwind CSS 3's default theme, so a style set here
// matches what its utility classes write: `p-4` is `padding: 1rem`.

/// Tailwind's spacing scale, from `0` and `px` to `96`.
macro_rules! spacing {
    ($($extra:literal),* $(,)?) => {
        &[
            $($extra,)*
            "0px", "1px", "0.125rem", "0.25rem", "0.375rem", "0.5rem", "0.625rem", "0.75rem",
            "0.875rem", "1rem", "1.25rem", "1.5rem", "1.75rem", "2rem", "2.25rem", "2.5rem",
            "2.75rem", "3rem", "3.5rem", "4rem", "5rem", "6rem", "7rem", "8rem", "9rem", "10rem",
            "11rem", "12rem", "13rem", "14rem", "15rem", "16rem", "18rem", "20rem", "24rem",
        ]
    };
}

/// Tailwind's spacing scale followed by its fractions, `1/2` to `full`.
macro_rules! fractions {
    ($($extra:literal),* $(,)?) => {
        &[
            $($extra,)*
            "0px", "1px", "0.125rem", "0.25rem", "0.375rem", "0.5rem", "0.625rem", "0.75rem",
            "0.875rem", "1rem", "1.25rem", "1.5rem", "1.75rem", "2rem", "2.25rem", "2.5rem",
            "2.75rem", "3rem", "3.5rem", "4rem", "5rem", "6rem", "7rem", "8rem", "9rem", "10rem",
            "11rem", "12rem", "13rem", "14rem", "15rem", "16rem", "18rem", "20rem", "24rem",
            "50%", "33.333333%", "66.666667%", "25%", "75%", "20%", "40%", "60%", "80%",
            "16.666667%", "83.333333%", "100%",
        ]
    };
}

const MARGINS: &[&str] = spacing!("auto");
const PADDINGS: &[&str] = spacing!();
const INSETS: &[&str] = fractions!("auto");
const WIDTHS: &[&str] = fractions!("auto", "100vw", "min-content", "max-content", "fit-content");
const HEIGHTS: &[&str] = fractions!(
    "auto",
    "100vh",
    "100dvh",
    "min-content",
    "max-content",
    "fit-content"
);
const MIN_WIDTHS: &[&str] = &["0px", "100%", "min-content", "max-content", "fit-content"];
const MIN_HEIGHTS: &[&str] = &[
    "0px",
    "100%",
    "100vh",
    "100dvh",
    "min-content",
    "max-content",
    "fit-content",
];
/// `max-w-xs` to `max-w-7xl`, `prose`, and the breakpoints.
const MAX_WIDTHS: &[&str] = &[
    "none",
    "0rem",
    "20rem",
    "24rem",
    "28rem",
    "32rem",
    "36rem",
    "42rem",
    "48rem",
    "56rem",
    "64rem",
    "72rem",
    "80rem",
    "100%",
    "min-content",
    "max-content",
    "fit-content",
    "65ch",
    "640px",
    "768px",
    "1024px",
    "1280px",
    "1536px",
];
const MAX_HEIGHTS: &[&str] = spacing!(
    "none",
    "100%",
    "100vh",
    "100dvh",
    "min-content",
    "max-content",
    "fit-content"
);
const GAPS: &[&str] = spacing!();
const FLEX_BASES: &[&str] = fractions!("auto");
const GRID_COLUMNS: &[&str] = &[
    "none",
    "repeat(1, minmax(0, 1fr))",
    "repeat(2, minmax(0, 1fr))",
    "repeat(3, minmax(0, 1fr))",
    "repeat(4, minmax(0, 1fr))",
    "repeat(5, minmax(0, 1fr))",
    "repeat(6, minmax(0, 1fr))",
    "repeat(7, minmax(0, 1fr))",
    "repeat(8, minmax(0, 1fr))",
    "repeat(9, minmax(0, 1fr))",
    "repeat(10, minmax(0, 1fr))",
    "repeat(11, minmax(0, 1fr))",
    "repeat(12, minmax(0, 1fr))",
    "subgrid",
];
const GRID_ROWS: &[&str] = &[
    "none",
    "repeat(1, minmax(0, 1fr))",
    "repeat(2, minmax(0, 1fr))",
    "repeat(3, minmax(0, 1fr))",
    "repeat(4, minmax(0, 1fr))",
    "repeat(5, minmax(0, 1fr))",
    "repeat(6, minmax(0, 1fr))",
    "repeat(12, minmax(0, 1fr))",
    "subgrid",
];
const GRID_COLUMN_SPANS: &[&str] = &[
    "auto",
    "span 1 / span 1",
    "span 2 / span 2",
    "span 3 / span 3",
    "span 4 / span 4",
    "span 5 / span 5",
    "span 6 / span 6",
    "span 7 / span 7",
    "span 8 / span 8",
    "span 9 / span 9",
    "span 10 / span 10",
    "span 11 / span 11",
    "span 12 / span 12",
    "1 / -1",
];
const GRID_ROW_SPANS: &[&str] = &[
    "auto",
    "span 1 / span 1",
    "span 2 / span 2",
    "span 3 / span 3",
    "span 4 / span 4",
    "span 5 / span 5",
    "span 6 / span 6",
    "span 12 / span 12",
    "1 / -1",
];
/// `text-xs` to `text-9xl`.
const FONT_SIZES: &[&str] = &[
    "0.75rem", "0.875rem", "1rem", "1.125rem", "1.25rem", "1.5rem", "1.875rem", "2.25rem", "3rem",
    "3.75rem", "4.5rem", "6rem", "8rem",
];
/// `font-thin` to `font-black`.
const FONT_WEIGHTS: &[&str] = &[
    "100", "200", "300", "400", "500", "600", "700", "800", "900",
];
/// `font-sans`, `font-serif` and `font-mono`.
const FONT_FAMILIES: &[&str] = &[
    "ui-sans-serif, system-ui, sans-serif, \"Apple Color Emoji\", \"Segoe UI Emoji\", \"Segoe UI Symbol\", \"Noto Color Emoji\"",
    "ui-serif, Georgia, Cambria, \"Times New Roman\", Times, serif",
    "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, \"Liberation Mono\", \"Courier New\", monospace",
];
/// `leading-none` to `leading-loose`, then `leading-3` to `leading-10`.
const LINE_HEIGHTS: &[&str] = &[
    "1", "1.25", "1.375", "1.5", "1.625", "2", "0.75rem", "1rem", "1.25rem", "1.5rem", "1.75rem",
    "2rem", "2.25rem", "2.5rem",
];
/// `tracking-tighter` to `tracking-widest`.
const LETTER_SPACINGS: &[&str] = &["-0.05em", "-0.025em", "0em", "0.025em", "0.05em", "0.1em"];
/// `rounded-none` to `rounded-full`.
const RADII: &[&str] = &[
    "0px", "0.125rem", "0.25rem", "0.375rem", "0.5rem", "0.75rem", "1rem", "1.5rem", "9999px",
];
/// `border-0` to `border-8`.
const BORDER_WIDTHS: &[&str] = &["0px", "1px", "2px", "4px", "8px"];
const OUTLINE_OFFSETS: &[&str] = &["0px", "1px", "2px", "4px", "8px"];
const OPACITIES: &[&str] = &[
    "0", "0.05", "0.1", "0.15", "0.2", "0.25", "0.3", "0.35", "0.4", "0.45", "0.5", "0.55", "0.6",
    "0.65", "0.7", "0.75", "0.8", "0.85", "0.9", "0.95", "1",
];
/// `shadow-sm` to `shadow-2xl`, `shadow-inner` and `shadow-none`.
const SHADOWS: &[&str] = &[
    "0 1px 2px 0 rgb(0 0 0 / 0.05)",
    "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)",
    "0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1)",
    "0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1)",
    "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)",
    "0 25px 50px -12px rgb(0 0 0 / 0.25)",
    "inset 0 2px 4px 0 rgb(0 0 0 / 0.05)",
    "none",
];
/// `blur-sm` to `blur-3xl`, then the other filters at full strength.
const FILTERS: &[&str] = &[
    "none",
    "blur(4px)",
    "blur(8px)",
    "blur(12px)",
    "blur(16px)",
    "blur(24px)",
    "blur(40px)",
    "blur(64px)",
    "grayscale(100%)",
    "invert(100%)",
    "sepia(100%)",
    "brightness(.5)",
    "brightness(1.25)",
    "contrast(1.25)",
    "saturate(1.5)",
    "drop-shadow(0 1px 2px rgb(0 0 0 / 0.1)) drop-shadow(0 1px 1px rgb(0 0 0 / 0.06))",
];
const BACKDROP_FILTERS: &[&str] = &[
    "none",
    "blur(4px)",
    "blur(8px)",
    "blur(12px)",
    "blur(16px)",
    "blur(24px)",
    "blur(40px)",
    "blur(64px)",
];
const TRANSFORMS: &[&str] = &[
    "none",
    "scale(0.95)",
    "scale(1.05)",
    "scale(1.1)",
    "rotate(45deg)",
    "rotate(90deg)",
    "rotate(180deg)",
    "translateY(-0.25rem)",
    "translateX(-50%)",
    "translate(-50%, -50%)",
];
const TRANSFORM_ORIGINS: &[&str] = &[
    "center",
    "top",
    "top right",
    "right",
    "bottom right",
    "bottom",
    "bottom left",
    "left",
    "top left",
];
/// `transition`, `transition-all`, `-colors`, `-opacity`, `-shadow`,
/// `-transform` and `transition-none`.
const TRANSITIONS: &[&str] = &[
    "color, background-color, border-color, text-decoration-color, fill, stroke, opacity, box-shadow, transform, filter, backdrop-filter 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    "all 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    "color, background-color, border-color, text-decoration-color, fill, stroke 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    "opacity 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    "box-shadow 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    "transform 150ms cubic-bezier(0.4, 0, 0.2, 1)",
    "none",
];
/// `animate-spin`, `-ping`, `-pulse`, `-bounce` and `animate-none`.
const ANIMATIONS: &[&str] = &[
    "spin 1s linear infinite",
    "ping 1s cubic-bezier(0, 0, 0.2, 1) infinite",
    "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite",
    "bounce 1s infinite",
    "none",
];
const Z_INDICES: &[&str] = &["auto", "0", "10", "20", "30", "40", "50"];
const ORDERS: &[&str] = &[
    "-9999", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "9999",
];
const FLEXES: &[&str] = &["1 1 0%", "1 1 auto", "0 1 auto", "none"];
const ASPECT_RATIOS: &[&str] = &["auto", "1 / 1", "16 / 9"];
const OBJECT_POSITIONS: &[&str] = &[
    "bottom",
    "center",
    "left",
    "left bottom",
    "left top",
    "right",
    "right bottom",
    "right top",
    "top",
];
const BORDER_STYLES: &[&str] = &[
    "none", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset",
];

/// The CSS properties, layout first, then box, text, and effects.
pub(crate) const CSS_PROPERTIES: &[Def] = &[
    choice!(
        "display",
        &[
            "block",
            "inline",
            "inline-block",
            "flex",
            "inline-flex",
            "grid",
            "inline-grid",
            "contents",
            "none",
        ]
    ),
    choice!(
        "position",
        &["static", "relative", "absolute", "fixed", "sticky"]
    ),
    choice!("top", INSETS),
    choice!("right", INSETS),
    choice!("bottom", INSETS),
    choice!("left", INSETS),
    choice!("inset", INSETS),
    choice!("z-index", Z_INDICES),
    choice!("float", &["none", "left", "right"]),
    choice!("clear", &["none", "left", "right", "both"]),
    choice!("box-sizing", &["content-box", "border-box"]),
    choice!("overflow", OVERFLOW),
    choice!("overflow-x", OVERFLOW),
    choice!("overflow-y", OVERFLOW),
    choice!("visibility", &["visible", "hidden", "collapse"]),
    choice!(
        "flex-direction",
        &["row", "row-reverse", "column", "column-reverse"]
    ),
    choice!("flex-wrap", &["nowrap", "wrap", "wrap-reverse"]),
    choice!("justify-content", DISTRIBUTION),
    choice!("align-items", ALIGNMENT),
    choice!("align-content", DISTRIBUTION),
    choice!(
        "align-self",
        &[
            "auto",
            "stretch",
            "flex-start",
            "flex-end",
            "center",
            "baseline"
        ]
    ),
    choice!("gap", GAPS),
    choice!("row-gap", GAPS),
    choice!("column-gap", GAPS),
    choice!("flex", FLEXES),
    choice!("flex-grow", &["0", "1"]),
    choice!("flex-shrink", &["0", "1"]),
    choice!("flex-basis", FLEX_BASES),
    choice!("order", ORDERS),
    choice!("grid-template-columns", GRID_COLUMNS),
    choice!("grid-template-rows", GRID_ROWS),
    text!("grid-template-areas"),
    choice!(
        "grid-auto-flow",
        &["row", "column", "dense", "row dense", "column dense"]
    ),
    choice!("grid-column", GRID_COLUMN_SPANS),
    choice!("grid-row", GRID_ROW_SPANS),
    text!("grid-area"),
    choice!("justify-items", &["start", "end", "center", "stretch"]),
    choice!(
        "justify-self",
        &["auto", "start", "end", "center", "stretch"]
    ),
    choice!("place-items", &["start", "end", "center", "stretch"]),
    choice!("width", WIDTHS),
    choice!("height", HEIGHTS),
    choice!("min-width", MIN_WIDTHS),
    choice!("min-height", MIN_HEIGHTS),
    choice!("max-width", MAX_WIDTHS),
    choice!("max-height", MAX_HEIGHTS),
    choice!("aspect-ratio", ASPECT_RATIOS),
    choice!(
        "object-fit",
        &["fill", "contain", "cover", "none", "scale-down"]
    ),
    choice!("object-position", OBJECT_POSITIONS),
    choice!("margin", MARGINS),
    choice!("margin-top", MARGINS),
    choice!("margin-right", MARGINS),
    choice!("margin-bottom", MARGINS),
    choice!("margin-left", MARGINS),
    choice!("padding", PADDINGS),
    choice!("padding-top", PADDINGS),
    choice!("padding-right", PADDINGS),
    choice!("padding-bottom", PADDINGS),
    choice!("padding-left", PADDINGS),
    text!("color"),
    choice!("font-family", FONT_FAMILIES),
    choice!("font-size", FONT_SIZES),
    choice!("font-weight", FONT_WEIGHTS),
    choice!("font-style", &["normal", "italic"]),
    choice!("line-height", LINE_HEIGHTS),
    choice!("letter-spacing", LETTER_SPACINGS),
    choice!(
        "text-align",
        &["left", "center", "right", "justify", "start", "end"]
    ),
    choice!(
        "text-decoration",
        &["none", "underline", "overline", "line-through"]
    ),
    choice!(
        "text-transform",
        &["none", "uppercase", "lowercase", "capitalize"]
    ),
    choice!("text-overflow", &["clip", "ellipsis"]),
    choice!("text-indent", PADDINGS),
    text!("text-shadow"),
    choice!(
        "white-space",
        &[
            "normal",
            "nowrap",
            "pre",
            "pre-wrap",
            "pre-line",
            "break-spaces"
        ]
    ),
    choice!(
        "word-break",
        &["normal", "break-all", "keep-all", "break-word"]
    ),
    choice!("overflow-wrap", &["normal", "break-word", "anywhere"]),
    choice!(
        "vertical-align",
        &[
            "baseline",
            "top",
            "middle",
            "bottom",
            "text-top",
            "text-bottom",
            "sub",
            "super"
        ]
    ),
    choice!(
        "list-style",
        &["none", "disc", "circle", "square", "decimal"]
    ),
    text!("background"),
    text!("background-color"),
    text!("background-image"),
    choice!("background-size", &["auto", "cover", "contain"]),
    choice!(
        "background-position",
        &["center", "top", "bottom", "left", "right"]
    ),
    choice!(
        "background-repeat",
        &[
            "repeat",
            "no-repeat",
            "repeat-x",
            "repeat-y",
            "space",
            "round"
        ]
    ),
    text!("border"),
    choice!("border-width", BORDER_WIDTHS),
    choice!("border-style", BORDER_STYLES),
    text!("border-color"),
    choice!("border-radius", RADII),
    text!("border-top"),
    text!("border-right"),
    text!("border-bottom"),
    text!("border-left"),
    choice!(
        "outline",
        &["2px solid transparent", "1px solid", "2px solid"]
    ),
    choice!("outline-offset", OUTLINE_OFFSETS),
    choice!("opacity", OPACITIES),
    choice!("box-shadow", SHADOWS),
    choice!("filter", FILTERS),
    choice!("backdrop-filter", BACKDROP_FILTERS),
    choice!("transform", TRANSFORMS),
    choice!("transform-origin", TRANSFORM_ORIGINS),
    choice!("transition", TRANSITIONS),
    choice!("animation", ANIMATIONS),
    choice!(
        "cursor",
        &[
            "auto",
            "default",
            "pointer",
            "text",
            "move",
            "grab",
            "not-allowed",
            "wait",
            "crosshair",
            "help"
        ]
    ),
    choice!("pointer-events", &["auto", "none"]),
    choice!("user-select", &["auto", "none", "text", "all"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_property_is_listed_twice() {
        let mut lists = vec![
            GLOBAL_ATTRIBUTES,
            ACCESSIBILITY_ATTRIBUTES,
            HOTWIRE_ATTRIBUTES,
            CSS_PROPERTIES,
        ];
        for tag in ["a", "input", "img", "form", "button", "textarea", "video"] {
            lists.push(tag_attributes(tag));
        }
        for name in ["form_with", "link_to", "text_field", "button_to", "render"] {
            lists.push(helper_options(name));
        }
        for list in lists {
            let mut names = list.iter().map(|def| def.name).collect::<Vec<_>>();
            let count = names.len();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), count, "{names:?}");
        }
    }
}
