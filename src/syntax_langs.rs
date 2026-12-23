//! 언어마다의 문법 표. 해석은 `syntax.rs` 가 한다.

/// 해석 방식이 갈리는 언어 묶음.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    /// 표의 규칙만으로 충분한 언어.
    Code,
    Cpp,
    Rust,
    Python,
    /// Godot 의 GDScript.
    Godot,
    Php,
    Lua,
    Haskell,
    Shell,
    Batch,
    Make,
    Html,
    Xml,
    Css,
    Yaml,
    Ini,
    Json,
    /// 대문자 낱말에 뜻이 없는 언어.
    Plain,
}

/// 문자열 규칙.
pub struct StrRule {
    pub open: &'static str,
    pub close: &'static str,
    /// 이스케이프 문자를 쓰는지.
    pub escape: bool,
    /// 여러 줄에 걸칠 수 있는지.
    pub multi: bool,
}

/// 한 언어의 문법. 낱말 목록은 공백으로 나눈다.
pub struct Lang {
    pub family: Family,
    pub line_comments: &'static [&'static str],
    pub block_comments: &'static [(&'static str, &'static str)],
    pub nested_comments: bool,
    /// 줄 주석 기호 앞에 공백이 있어야 하는지.
    pub spaced_comments: bool,
    /// 긴 기호를 먼저 적는다.
    pub strings: &'static [StrRule],
    pub escape: char,
    /// `'a'` 만 문자이고 홀로 쓴 `'` 는 문자열을 열지 않는다.
    pub char_literals: bool,
    pub keywords: &'static str,
    pub types: &'static str,
    pub constants: &'static str,
    /// 줄 처음의 `#낱말` 이 전처리기인지.
    pub directives: bool,
    pub regex: bool,
    /// `$` 를 이름의 글자로 본다.
    pub dollar_words: bool,
    /// `$이름` 이 변수다.
    pub dollar_variables: bool,
    /// `@이름` 이 데코레이터다.
    pub at_words: bool,
    /// `@이름` 이 변수다.
    pub at_variables: bool,
    /// `:이름` 이 심볼이다.
    pub symbols: bool,
    pub heredocs: bool,
    /// 백틱 문자열 안의 `${}` 가 코드다.
    pub templates: bool,
    /// `"이름":` 이나 `이름:` 이 키다.
    pub string_keys: bool,
    /// 키워드의 대소문자를 가리지 않는다.
    pub fold: bool,
    /// 이름에 `-` 를 쓴다.
    pub dashes: bool,
    /// 이름과 `(` 사이에 공백이 있어도 함수 호출로 본다.
    pub spaced_calls: bool,
    /// 대문자로 시작하는 이름은 타입이다.
    pub capital_types: bool,
}

/// 한 줄짜리 문자열. (2026-12-23)
const fn short(quote: &'static str) -> StrRule {
    rule(quote, quote, true, false)
}

/// 여러 줄에 걸칠 수 있는 문자열. (2026-12-23)
const fn long(quote: &'static str) -> StrRule {
    rule(quote, quote, true, true)
}

/// 이스케이프가 없는 여러 줄 문자열. (2026-12-23)
const fn raw(quote: &'static str) -> StrRule {
    rule(quote, quote, false, true)
}

/// 문자열 규칙 하나를 만든다. (2026-12-23)
const fn rule(open: &'static str, close: &'static str, escape: bool, multi: bool) -> StrRule {
    StrRule {
        open,
        close,
        escape,
        multi,
    }
}

const SLASHES: &[&str] = &["//"];
const HASH: &[&str] = &["#"];
const STARS: &[(&str, &str)] = &[("/*", "*/")];
const QUOTES: &[StrRule] = &[short("\""), short("'")];
const TRIPLE: &[StrRule] = &[long("\"\"\""), short("\""), short("'")];

/// 가장 흔한 모양 — C 식 주석과 따옴표 문자열.
const BASE: Lang = Lang {
    family: Family::Code,
    line_comments: SLASHES,
    block_comments: STARS,
    nested_comments: false,
    spaced_comments: false,
    strings: QUOTES,
    escape: '\\',
    char_literals: false,
    keywords: "",
    types: "",
    constants: "true false null",
    directives: false,
    regex: false,
    dollar_words: false,
    dollar_variables: false,
    at_words: false,
    at_variables: false,
    symbols: false,
    heredocs: false,
    templates: false,
    string_keys: false,
    fold: false,
    dashes: false,
    spaced_calls: false,
    capital_types: true,
};

/// `#` 주석을 쓰는 언어의 기본값.
const SCRIPT: Lang = Lang {
    line_comments: HASH,
    block_comments: &[],
    ..BASE
};

const C_TYPES: &str = "int char short long float double void signed unsigned bool _Bool FILE auto \
                       wchar_t char8_t char16_t char32_t";

static C: Lang = Lang {
    family: Family::Cpp,
    keywords: "break case const continue default do else enum extern for goto if inline register \
               restrict return sizeof static struct switch typedef union volatile while _Atomic \
               _Generic _Noreturn _Static_assert _Thread_local",
    types: C_TYPES,
    constants: "true false NULL",
    directives: true,
    spaced_calls: true,
    ..BASE
};

const CPP: Lang = Lang {
    family: Family::Cpp,
    keywords: "alignas alignof and asm break case catch class co_await co_return co_yield concept \
               const const_cast consteval constexpr constinit continue decltype default delete do \
               dynamic_cast else enum explicit export extern final for friend goto if inline \
               module mutable namespace new noexcept not operator or override private protected \
               public register reinterpret_cast requires return sizeof static static_assert \
               static_cast struct switch template this thread_local throw try typedef typeid \
               typename union using virtual volatile while xor",
    types: C_TYPES,
    constants: "true false nullptr NULL",
    directives: true,
    spaced_calls: true,
    ..BASE
};
static CPP_LANG: Lang = CPP;

static OBJC: Lang = Lang {
    at_words: true,
    types: "int char short long float double void signed unsigned bool BOOL id instancetype SEL",
    constants: "true false nil Nil NULL YES NO self super",
    ..CPP
};

static CSHARP: Lang = Lang {
    strings: &[
        raw("\"\"\""),
        rule("$@\"", "\"", false, true),
        rule("@$\"", "\"", false, true),
        rule("@\"", "\"", false, true),
        short("\""),
        short("'"),
    ],
    directives: true,
    keywords: "abstract as async await base break case catch checked class const continue default \
               delegate do else enum event explicit extern finally fixed for foreach get goto if \
               implicit in init interface internal is lock namespace new operator out override \
               params partial private protected public readonly record ref required return sealed \
               set sizeof stackalloc static struct switch this throw try typeof unchecked unsafe \
               using var virtual volatile when where while with yield",
    types: "bool byte char decimal double dynamic float int long nint nuint object sbyte short \
            string uint ulong ushort void",
    ..BASE
};

static JAVA: Lang = Lang {
    strings: TRIPLE,
    at_words: true,
    keywords: "abstract as assert break case catch class const continue def default do else enum \
               exports extends final finally for goto if implements import in instanceof interface \
               module native new non-sealed package permits private protected public record \
               requires return sealed static strictfp super switch synchronized this throw throws \
               trait transient try var volatile while yield",
    types: "boolean byte char double float int long short void",
    ..BASE
};

static KOTLIN: Lang = Lang {
    strings: &[raw("\"\"\""), short("\""), short("'")],
    nested_comments: true,
    at_words: true,
    keywords: "abstract actual annotation as break by catch class companion const constructor \
               continue crossinline data do else enum expect external final finally for fun if \
               import in infix init inline inner interface internal is lateinit noinline object \
               open operator out override package private protected public reified return sealed \
               super suspend tailrec this throw try typealias val var vararg when where while",
    ..BASE
};

static SCALA: Lang = Lang {
    strings: &[raw("\"\"\""), short("\"")],
    char_literals: true,
    nested_comments: true,
    at_words: true,
    keywords: "abstract case catch class def do else end enum export extends final finally for \
               given if implicit import inline lazy match new object opaque override package \
               private protected return sealed super then this throw trait try type using val var \
               while with yield",
    ..BASE
};

static SWIFT: Lang = Lang {
    strings: &[long("\"\"\""), short("\"")],
    nested_comments: true,
    at_words: true,
    directives: true,
    keywords: "actor any as associatedtype async await break case catch class continue convenience \
               default defer deinit didSet do dynamic else enum extension fallthrough fileprivate \
               final for func get guard if import in indirect infix init inout internal is lazy let \
               mutating nonisolated nonmutating open operator optional override postfix precedencegroup \
               prefix private protocol public repeat required rethrows return self set some static \
               struct subscript super switch throw throws try typealias unowned var weak where while \
               willSet",
    constants: "true false nil",
    ..BASE
};

static GO: Lang = Lang {
    strings: &[short("\""), short("'"), raw("`")],
    keywords: "break case chan const continue default defer else fallthrough for func go goto if \
               import interface map package range return select struct switch type var",
    types: "any bool byte comparable complex64 complex128 error float32 float64 int int8 int16 \
            int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr",
    constants: "true false nil iota",
    ..BASE
};

static RUST: Lang = Lang {
    family: Family::Rust,
    strings: &[long("\"")],
    char_literals: true,
    nested_comments: true,
    keywords:
        "as async await break const continue crate dyn else enum extern fn for if impl in let \
               loop match mod move mut pub ref return self static struct super trait type union \
               unsafe use where while",
    types: "bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize Self",
    constants: "true false",
    ..BASE
};

static PYTHON: Lang = Lang {
    family: Family::Python,
    strings: &[long("\"\"\""), long("'''"), short("\""), short("'")],
    at_words: true,
    keywords:
        "and as assert async await break case class continue def del elif else except finally \
               for from global if import in is lambda match nonlocal not or pass raise return try \
               while with yield",
    types: "bool bytes complex dict float frozenset int list object set str tuple",
    constants: "True False None self cls NotImplemented Ellipsis",
    ..SCRIPT
};

/// Godot 토크나이저(`gdscript_tokenizer.cpp`)의 낱말. 문자열은 모두 줄을 넘을 수 있다.
static GDSCRIPT: Lang = Lang {
    family: Family::Godot,
    strings: &[
        rule("&\"\"\"", "\"\"\"", true, true),
        rule("^\"\"\"", "\"\"\"", true, true),
        rule("&'''", "'''", true, true),
        rule("^'''", "'''", true, true),
        rule("&\"", "\"", true, true),
        rule("^\"", "\"", true, true),
        rule("&'", "'", true, true),
        rule("^'", "'", true, true),
        long("\"\"\""),
        long("'''"),
        long("\""),
        long("'"),
    ],
    at_words: true,
    keywords:
        "and as assert await break breakpoint class class_name const continue elif else enum \
               extends for func if in is match namespace not or pass preload return signal static \
               super trait var when while yield",
    types: "void bool int float String StringName NodePath Vector2 Vector2i Rect2 Rect2i Vector3 \
            Vector3i Vector4 Vector4i Transform2D Transform3D Plane Quaternion AABB Basis \
            Projection Color RID Object Array Dictionary Signal Callable Variant PackedByteArray \
            PackedInt32Array PackedInt64Array PackedFloat32Array PackedFloat64Array \
            PackedStringArray PackedVector2Array PackedVector3Array PackedVector4Array \
            PackedColorArray",
    constants: "true false null self PI TAU INF NAN",
    ..SCRIPT
};

/// JS 문자열 규칙 중 백틱의 번호.
pub const TEMPLATE_RULE: u8 = 2;
const JS_STRINGS: &[StrRule] = &[short("\""), short("'"), long("`")];

const JS_BASE: Lang = Lang {
    strings: JS_STRINGS,
    regex: true,
    dollar_words: true,
    at_words: true,
    templates: true,
    string_keys: true,
    keywords:
        "as async await break case catch class const continue debugger default delete do else \
               export extends finally for from function get if import in instanceof let new of \
               return set static super switch this throw try typeof var void while with yield",
    constants: "true false null undefined NaN Infinity",
    ..BASE
};
pub static JS: Lang = JS_BASE;

static TS: Lang = Lang {
    keywords: "abstract as async asserts await break case catch class const continue debugger \
               declare default delete do else enum export extends finally for from function get if \
               implements import in infer instanceof interface is keyof let namespace new of \
               override private protected public readonly return satisfies set static super switch \
               this throw try type typeof var while with yield",
    types: "any bigint boolean never number object string symbol unknown void",
    ..JS_BASE
};

static RUBY: Lang = Lang {
    block_comments: &[("=begin", "=end")],
    strings: &[long("\""), long("'"), long("`")],
    regex: true,
    dollar_variables: true,
    at_variables: true,
    symbols: true,
    heredocs: true,
    keywords: "alias and begin break case class def defined do else elsif end ensure for if in \
               include extend loop module next not or private protected public raise redo require \
               require_relative rescue retry return super then undef unless until when while yield \
               attr_accessor attr_reader attr_writer",
    constants: "true false nil self",
    ..SCRIPT
};

static PHP: Lang = Lang {
    family: Family::Php,
    line_comments: &["//", "#"],
    strings: &[long("\""), long("'"), long("`")],
    dollar_variables: true,
    heredocs: true,
    keywords: "abstract and as break callable case catch class clone const continue declare default \
               do echo else elseif empty enddeclare endfor endforeach endif endswitch endwhile enum \
               exit extends final finally fn for foreach function global goto if implements include \
               include_once instanceof insteadof interface isset list match namespace new or print \
               private protected public readonly require require_once return static switch throw \
               trait try unset use var while xor yield",
    types: "array bool float int iterable mixed never object string void",
    constants: "true false null TRUE FALSE NULL self parent",
    ..BASE
};

static PERL: Lang = Lang {
    block_comments: &[
        ("=pod", "=cut"),
        ("=head", "=cut"),
        ("=over", "=cut"),
        ("=begin", "=cut"),
    ],
    spaced_comments: true,
    regex: true,
    dollar_variables: true,
    at_variables: true,
    heredocs: true,
    keywords: "and cmp continue die do else elsif eq eval for foreach ge given goto gt if last le \
               local lt my ne next no not or our package print redo require return say sub unless \
               until use when while xor",
    constants: "undef __FILE__ __LINE__ __PACKAGE__",
    ..SCRIPT
};

static LUA: Lang = Lang {
    family: Family::Lua,
    line_comments: &["--"],
    keywords:
        "and break do else elseif end for function goto if in local not or repeat return then \
               until while",
    constants: "true false nil self",
    ..SCRIPT
};

const SHELL_BASE: Lang = Lang {
    family: Family::Shell,
    spaced_comments: true,
    strings: &[rule("$'", "'", true, true), long("\""), raw("'")],
    dollar_variables: true,
    heredocs: true,
    dashes: true,
    capital_types: false,
    keywords:
        "alias break case continue declare do done elif else esac eval exec exit export fi for \
               function if in local readonly return select set shift source then time trap typeset \
               unalias unset until while",
    constants: "true false",
    ..SCRIPT
};
static SHELL: Lang = SHELL_BASE;

static FISH: Lang = Lang {
    heredocs: false,
    keywords: "and begin break case continue else end exit for function if in not or return set \
               source switch while",
    ..SHELL_BASE
};

static POWERSHELL: Lang = Lang {
    block_comments: &[("<#", "#>")],
    strings: &[
        rule("@\"", "\"@", false, true),
        rule("@'", "'@", false, true),
        long("\""),
        raw("'"),
    ],
    escape: '`',
    dollar_variables: true,
    fold: true,
    dashes: true,
    keywords: "begin break catch class continue data do dynamicparam else elseif end enum exit \
               filter finally for foreach function if in param process return switch throw trap try \
               until using while",
    constants: "",
    ..SCRIPT
};

static BATCH: Lang = Lang {
    family: Family::Batch,
    line_comments: &[],
    strings: &[rule("\"", "\"", false, false)],
    fold: true,
    keywords: "call cd cls copy defined del do echo else endlocal errorlevel exist exit for goto if \
               in md mkdir move not pause popd pushd rd ren rmdir set setlocal shift start title type",
    constants: "nul off on",
    ..SCRIPT
};

static SQL: Lang = Lang {
    family: Family::Plain,
    line_comments: &["--"],
    strings: &[raw("'"), raw("\""), raw("`")],
    fold: true,
    keywords: "add all alter and any as asc begin between by cascade case check column commit \
               constraint create cross database declare default delete desc distinct drop else end \
               except exec execute exists explain fetch for foreign from full function grant group \
               having if in index inner insert intersect into is join key left like limit merge \
               natural not offset on or order outer over partition primary procedure recursive \
               references rename replace return returning returns revoke right rollback select set \
               table then to transaction trigger truncate union unique update using values view when \
               where while with",
    types: "bigint binary bit blob boolean bytea char date datetime decimal double float int integer \
            interval json jsonb money nchar numeric nvarchar real serial smallint text time \
            timestamp tinyint uuid varbinary varchar",
    ..BASE
};

pub static HTML: Lang = Lang {
    family: Family::Html,
    ..BASE
};
static XML: Lang = Lang {
    family: Family::Xml,
    ..BASE
};

static CSS: Lang = Lang {
    family: Family::Css,
    line_comments: &[],
    ..BASE
};
/// `//` 주석도 쓰는 SCSS·LESS. HTML 의 `<style>` 에도 쓴다.
pub static SCSS: Lang = Lang {
    family: Family::Css,
    ..BASE
};

/// 따옴표 없는 YAML 값 중 상수.
pub const YAML_CONSTANTS: &str =
    "true false null yes no on off True False Null Yes No On Off TRUE \
                                  FALSE NULL YES NO ON OFF ~";
static YAML: Lang = Lang {
    family: Family::Yaml,
    spaced_comments: true,
    constants: YAML_CONSTANTS,
    ..SCRIPT
};

static TOML: Lang = Lang {
    family: Family::Ini,
    strings: &[
        long("\"\"\""),
        raw("'''"),
        short("\""),
        rule("'", "'", false, false),
    ],
    constants: "true false inf nan",
    ..SCRIPT
};

static INI: Lang = Lang {
    family: Family::Ini,
    line_comments: &["#", ";"],
    spaced_comments: true,
    strings: &[short("\"")],
    constants: "true false yes no on off",
    ..SCRIPT
};

static JSON: Lang = Lang {
    family: Family::Json,
    strings: &[short("\"")],
    string_keys: true,
    ..BASE
};

static MAKE: Lang = Lang {
    family: Family::Make,
    dollar_variables: true,
    keywords:
        "define else endef endif export ifdef ifeq ifndef ifneq include override unexport vpath",
    constants: "",
    capital_types: false,
    ..SCRIPT
};

static CMAKE: Lang = Lang {
    family: Family::Plain,
    block_comments: &[("#[[", "]]")],
    strings: &[long("\"")],
    dollar_variables: true,
    fold: true,
    keywords:
        "and break continue else elseif endforeach endfunction endif endmacro endwhile exists \
               foreach function if include macro matches not or return set strequal while",
    constants: "on off true false",
    ..SCRIPT
};

static DOCKER: Lang = Lang {
    spaced_comments: true,
    dollar_variables: true,
    capital_types: false,
    keywords:
        "ADD ARG AS CMD COPY ENTRYPOINT ENV EXPOSE FROM HEALTHCHECK LABEL MAINTAINER ONBUILD \
               RUN SHELL STOPSIGNAL USER VOLUME WORKDIR",
    ..SCRIPT
};

static DART: Lang = Lang {
    strings: &[long("\"\"\""), long("'''"), short("\""), short("'")],
    nested_comments: true,
    at_words: true,
    keywords: "abstract as assert async await base break case catch class const continue covariant \
               default deferred do else enum export extends extension external factory final finally \
               for get if implements import in interface is late library mixin new of on operator \
               part required rethrow return sealed set static super switch sync this throw try \
               typedef var when while with yield",
    types: "bool double dynamic int num void",
    ..BASE
};

static HASKELL: Lang = Lang {
    family: Family::Haskell,
    line_comments: &["--"],
    block_comments: &[("{-", "-}")],
    nested_comments: true,
    strings: &[short("\"")],
    char_literals: true,
    keywords:
        "as case class data default deriving do else family forall foreign hiding if import in \
               infix infixl infixr instance let module newtype of qualified then type where",
    constants: "True False otherwise",
    ..BASE
};

static R: Lang = Lang {
    strings: &[long("\""), long("'"), raw("`")],
    keywords: "break else for function if in next repeat return while library require",
    constants: "TRUE FALSE NULL NA NaN Inf",
    ..SCRIPT
};

static JULIA: Lang = Lang {
    block_comments: &[("#=", "=#")],
    nested_comments: true,
    strings: &[long("\"\"\""), long("\"")],
    char_literals: true,
    at_words: true,
    keywords: "abstract baremodule begin break catch const continue do else elseif end export \
               finally for function global if import in isa let local macro module mutable primitive \
               quote return struct try type using where while",
    constants: "true false nothing missing NaN Inf",
    ..SCRIPT
};

static ZIG: Lang = Lang {
    block_comments: &[],
    at_words: true,
    keywords:
        "align and anytype asm async await break catch comptime const continue defer else enum \
               errdefer error export extern fn for if inline noalias or orelse packed pub resume \
               return struct suspend switch test threadlocal try union unreachable usingnamespace \
               var volatile while",
    types: "bool f16 f32 f64 f128 i8 i16 i32 i64 i128 isize type u8 u16 u32 u64 u128 usize void \
            anyerror anyopaque noreturn",
    constants: "true false null undefined",
    ..BASE
};

static ELIXIR: Lang = Lang {
    strings: &[long("\"\"\""), long("'''"), long("\""), long("'")],
    at_words: true,
    symbols: true,
    keywords: "after alias and case catch cond def defdelegate defexception defguard defimpl \
               defmacro defmacrop defmodule defoverridable defp defprotocol defstruct do else end \
               fn for if import in not or quote raise receive require rescue super throw try unless \
               unquote use when with",
    constants: "true false nil",
    ..SCRIPT
};

static PROTO: Lang = Lang {
    keywords: "enum extend extensions import map message oneof option optional package public \
               repeated required reserved returns rpc service stream syntax to",
    types: "bool bytes double fixed32 fixed64 float int32 int64 sfixed32 sfixed64 sint32 sint64 \
            string uint32 uint64",
    ..BASE
};

static TERRAFORM: Lang = Lang {
    line_comments: &["#", "//"],
    strings: &[short("\"")],
    dashes: true,
    keywords: "data dynamic for for_each if in locals module moved output provider provisioner \
               resource terraform variable",
    types: "any bool list map number object set string tuple",
    ..BASE
};

/// 확장자나 파일 이름(소문자)과 언어.
const NAMES: &[(&str, &Lang)] = &[
    ("c", &C),
    ("h hpp hh hxx cpp cc cxx c++ ino cu", &CPP_LANG),
    ("m mm", &OBJC),
    ("cs csx", &CSHARP),
    ("java groovy gradle jenkinsfile", &JAVA),
    ("kt kts", &KOTLIN),
    ("scala sc sbt", &SCALA),
    ("swift", &SWIFT),
    ("go", &GO),
    ("rs", &RUST),
    ("py pyw pyi", &PYTHON),
    ("gd", &GDSCRIPT),
    ("js mjs cjs jsx", &JS),
    ("ts mts cts tsx", &TS),
    ("rb rake gemspec gemfile rakefile podfile", &RUBY),
    ("php phtml", &PHP),
    ("pl pm", &PERL),
    ("lua", &LUA),
    (
        "sh bash zsh ksh command bashrc bash_profile bash_aliases profile zshrc zprofile zshenv \
         pkgbuild",
        &SHELL,
    ),
    ("fish", &FISH),
    ("ps1 psm1 psd1", &POWERSHELL),
    ("bat cmd", &BATCH),
    ("sql", &SQL),
    ("html htm xhtml vue svelte", &HTML),
    (
        "xml svg xsl xslt xsd plist csproj vcxproj props targets xaml rss",
        &XML,
    ),
    ("css", &CSS),
    ("scss less sass", &SCSS),
    ("yaml yml", &YAML),
    ("toml", &TOML),
    (
        "ini cfg conf properties env editorconfig gitconfig desktop service",
        &INI,
    ),
    (
        "json jsonc geojson webmanifest ipynb jsonl ndjson json5",
        &JSON,
    ),
    ("mk makefile gnumakefile", &MAKE),
    ("cmake cmakelists.txt", &CMAKE),
    ("dockerfile containerfile", &DOCKER),
    ("dart", &DART),
    ("hs", &HASKELL),
    ("r", &R),
    ("jl", &JULIA),
    ("zig", &ZIG),
    ("ex exs", &ELIXIR),
    ("proto", &PROTO),
    ("tf tfvars hcl", &TERRAFORM),
];

/// 확장자로 언어를 찾는다. (2026-12-23)
fn by_name(name: &str) -> Option<&'static Lang> {
    NAMES
        .iter()
        .find(|(names, _)| names.split_ascii_whitespace().any(|n| n == name))
        .map(|(_, lang)| *lang)
}

/// 경로의 파일 이름, 확장자, 첫 줄의 `#!` 순서로 언어를 찾는다. (2026-12-23)
pub fn find(path: &str, first_line: &str) -> Option<&'static Lang> {
    let file = path.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    if let Some((_, ext)) = file.rsplit_once('.') {
        return by_name(&file).or_else(|| by_name(ext));
    }
    // 확장자가 없으면 이름 전체가 정해진 파일이거나 `#!` 스크립트다.
    let known = [
        "makefile",
        "gnumakefile",
        "dockerfile",
        "containerfile",
        "gemfile",
        "rakefile",
        "podfile",
        "jenkinsfile",
        "pkgbuild",
    ];
    if known.contains(&file.as_str()) {
        return by_name(&file);
    }
    let mut words = first_line.strip_prefix("#!")?.split_whitespace();
    let mut program = words.next()?.rsplit('/').next()?;
    if program == "env" {
        program = words.find(|w| !w.starts_with('-'))?;
    }
    match program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
        "sh" | "bash" | "zsh" | "ksh" | "dash" | "ash" => Some(&SHELL),
        "fish" => Some(&FISH),
        "python" | "pypy" => Some(&PYTHON),
        "node" | "deno" | "bun" => Some(&JS),
        "ruby" => Some(&RUBY),
        "perl" => Some(&PERL),
        "php" => Some(&PHP),
        "lua" => Some(&LUA),
        "pwsh" => Some(&POWERSHELL),
        _ => None,
    }
}

/// 언어마다 대표 파일 이름 하나(테스트용). (2026-12-23)
#[cfg(test)]
pub fn all() -> impl Iterator<Item = &'static str> {
    NAMES.iter().map(|(names, _)| {
        let first = names.split_ascii_whitespace().next().unwrap_or("");
        match first {
            "" => "x",
            "dockerfile" => "dockerfile",
            other => Box::leak(format!("a.{other}").into_boxed_str()),
        }
    })
}
