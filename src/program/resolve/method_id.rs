//! The AL compiler's method id: the number BC's transpiled C# names a routine by
//! (`[MethodId(n)]` on the method, `InvokeAsync(n, …)` at a call), and the `Id` of
//! a method in `SymbolReference.json`.
//!
//! Synthesized source for a runtime package without AL (spec
//! `2026-10-28-transpiled-runtime-bodies-design.md` §8.3) can name a call into
//! another app only by this id: the C# carries no method name, and the target app
//! may be source-only (no symbols to look the id up in). The resolver binds such a
//! call by computing the id of each candidate routine from its declared
//! signature ([`method_id`]).
//!
//! The rule (runtime ≥ Spring 2021, alc 18.0 `MethodSymbol.CalculateMethodId`,
//! reimplemented from its behaviour, checked against alc-compiled probes and
//! against every computable method of a real package's symbols):
//! - FNV-1a over the UTF-16LE bytes of the name upper-cased like .NET
//!   `ToUpperInvariant`, one char to one char (`al_syntax::upper_identifier`,
//!   ENG-136: `ß` stays `ß`);
//! - [`combine`] with the return type's kind (0 for none);
//! - per parameter, `combine` its index, its `var` flag (1/0) and its kind, the
//!   `_ReturnValue` bit cleared for the kinds [`MASKED_KINDS`] lists, an array
//!   being `Array`;
//! - when the routine can be overloaded (not an event publisher or subscriber)
//!   and a parameter's kind is in [`SUBTYPE_KINDS`], each parameter also
//!   combines its subtype hash: an object type's object id, an interface's
//!   FNV-1a of its declared (not upper-cased) name, 1 for any other type.
//!   A generic (`List`, `Dictionary`) or `DotNet` parameter's subtype hash is not
//!   reproducible here: such a signature has no id ([`None`]), so a call to it
//!   stays unresolved.

use al_syntax::ir::ObjectKind;

/// alc's `Hash.Combine`: `((a << 5) + a + (a >> 27)) ^ b` on `i32`, the shift
/// arithmetic.
pub(crate) fn combine(a: i32, b: i32) -> i32 {
    (a.wrapping_shl(5).wrapping_add(a).wrapping_add(a >> 27)) ^ b
}

/// FNV-1a over the UTF-16LE bytes of `s`.
pub(crate) fn fnv_utf16(s: &str) -> i32 {
    let mut h: i32 = -2128831035;
    for unit in s.encode_utf16() {
        for b in unit.to_le_bytes() {
            h = (h ^ i32::from(b)).wrapping_mul(16777619);
        }
    }
    h
}

/// The `_ReturnValue` bit of a kind.
const RETURN_VALUE_BIT: i32 = 524288;

/// The kind of an array parameter.
const ARRAY: i32 = 1;

/// `NavTypeKind` values of the AL type keywords a signature can name. Matched
/// case-insensitively against a type's first word.
const KINDS: &[(&str, i32)] = &[
    ("Boolean", 12451842),
    ("Byte", 3014659),
    ("Char", 3014660),
    ("Integer", 12451845),
    ("BigInteger", 12451846),
    ("Decimal", 12451847),
    ("Option", 12451848),
    ("Text", 16646153),
    ("Code", 16646154),
    ("DateTime", 12451853),
    ("Time", 12451854),
    ("Date", 12451855),
    ("DateFormula", 12451856),
    ("Duration", 12451857),
    ("Guid", 12451858),
    ("Enum", 12451896),
    ("Action", 983060),
    ("TableConnectionType", 983061),
    ("SecurityFilter", 983062),
    ("TransactionType", 983063),
    ("DefaultLayout", 983064),
    ("TextEncoding", 983065),
    ("ExecutionMode", 983066),
    ("ObjectType", 983067),
    ("ClientType", 983069),
    ("ReportFormat", 983070),
    ("FieldType", 983072),
    ("FieldClass", 983073),
    ("NotificationScope", 983074),
    ("Notification", 917539),
    ("Verbosity", 983076),
    ("DataClassification", 983077),
    ("TelemetryScope", 983078),
    ("CommitBehavior", 65575),
    ("RecordId", 12451880),
    ("RecordRef", 917545),
    ("FieldRef", 917546),
    ("KeyRef", 917547),
    ("TableFilter", 11534380),
    ("InStream", 917549),
    ("OutStream", 917550),
    ("BigText", 3014703),
    ("Blob", 3145776),
    ("PageStyle", 983089),
    ("Variant", 917554),
    ("DotNet", 393268),
    ("Media", 11534389),
    ("MediaSet", 11534390),
    ("TestAction", 70),
    ("TestField", 71),
    ("TestRequestPage", 262216),
    ("TestPage", 393289),
    ("TestFilterField", 74),
    ("TestPart", 75),
    ("TestFilter", 76),
    ("File", 393296),
    ("FilterPageBuilder", 917585),
    ("Dialog", 131154),
    ("SessionSettings", 917587),
    ("JsonToken", 917594),
    ("JsonObject", 917595),
    ("JsonArray", 917596),
    ("JsonValue", 917597),
    ("HttpClient", 917598),
    ("HttpRequestMessage", 917599),
    ("HttpResponseMessage", 917600),
    ("HttpHeaders", 917601),
    ("HttpContent", 917602),
    ("TextBuilder", 917603),
    ("Record", 917604),
    ("Codeunit", 917605),
    ("Page", 917606),
    ("Report", 917607),
    ("XmlPort", 917608),
    ("Query", 917609),
    ("ControlAddIn", 393325),
    ("XmlAttribute", 917624),
    ("XmlAttributeCollection", 917625),
    ("XmlComment", 917626),
    ("XmlCData", 917627),
    ("XmlDeclaration", 917628),
    ("XmlDocument", 917629),
    ("XmlDocumentType", 917630),
    ("XmlElement", 917631),
    ("XmlNamespaceManager", 917632),
    ("XmlNameTable", 917633),
    ("XmlNode", 917634),
    ("XmlNodeList", 917635),
    ("XmlProcessingInstruction", 917636),
    ("XmlText", 917637),
    ("XmlReadOptions", 917638),
    ("XmlWriteOptions", 917639),
    ("TestPermissions", 983238),
    ("TransactionModel", 983239),
    ("List", 917710),
    ("Dictionary", 917711),
    ("ExecutionContext", 983248),
    ("Version", 917713),
    ("ModuleInfo", 917714),
    ("ModuleDependencyInfo", 917715),
    ("WebServiceActionContext", 393428),
    ("WebServiceActionResultCode", 393429),
    ("DataScope", 983254),
    ("ErrorType", 983255),
    ("ErrorInfo", 917720),
    ("PageBackgroundTaskErrorLevel", 983257),
    ("Interface", 917722),
    ("AuditCategory", 983265),
    ("SecurityOperationResult", 983266),
    ("ErrorBehavior", 65763),
    ("PermissionObjectType", 65764),
    ("ReportLayoutType", 983269),
    ("InherentPermissionsScope", 65766),
    ("DataTransfer", 917735),
    ("IsolationLevel", 983272),
    ("SecretText", 917737),
    ("PromptMode", 983274),
    ("FileUpload", 917739),
    ("Cookie", 917740),
    ("HttpRequestType", 983277),
    ("TestHttpRequestMessage", 917742),
    ("TestHttpResponseMessage", 917743),
    ("DataSourceContext", 917744),
    ("TestHandlerContext", 917745),
];

/// The kinds whose `_ReturnValue` bit a parameter's kind clears
/// (`ReturnValuesAddedForRuntimeVersion7`).
const MASKED_KINDS: &[&str] = &[
    "TestRequestPage",
    "TestPage",
    "File",
    "Notification",
    "RecordRef",
    "FieldRef",
    "KeyRef",
    "InStream",
    "OutStream",
    "Variant",
    "FilterPageBuilder",
    "SessionSettings",
    "HttpClient",
    "HttpRequestMessage",
    "HttpResponseMessage",
    "HttpContent",
    "Record",
    "Codeunit",
    "Page",
    "Report",
    "XmlPort",
    "Query",
    "List",
    "Dictionary",
    "Interface",
    "NotificationScope",
    "DateFormula",
    "RecordId",
];

/// The kinds that make an overloadable routine combine every parameter's
/// subtype hash (`IsParameterWithSubtype`).
const SUBTYPE_KINDS: &[&str] = &[
    "TestRequestPage",
    "DotNet",
    "TestPage",
    "Record",
    "Codeunit",
    "Page",
    "XmlPort",
    "Query",
    "List",
    "Dictionary",
    "Interface",
    "Enum",
];

/// A declared type, as far as the method id reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeShape {
    /// The canonical keyword (`KINDS`' spelling), `"Array"` for an array.
    keyword: &'static str,
    kind: i32,
    /// The text after the keyword (an object type's reference, an
    /// interface's name), trimmed, `temporary` removed. Empty when none.
    pub(crate) subtype_text: String,
}

impl TypeShape {
    /// The object kind whose id is this type's subtype hash, if it is one.
    pub(crate) fn subtype_object_kind(&self) -> Option<ObjectKind> {
        Some(match self.keyword {
            "Record" => ObjectKind::Table,
            "Codeunit" => ObjectKind::Codeunit,
            "Page" | "TestPage" => ObjectKind::Page,
            "XmlPort" => ObjectKind::XmlPort,
            "Query" => ObjectKind::Query,
            "Enum" => ObjectKind::Enum,
            "TestRequestPage" => ObjectKind::Report,
            _ => return None,
        })
    }

    pub(crate) fn is_interface(&self) -> bool {
        self.keyword == "Interface"
    }

    fn triggers_subtypes(&self) -> bool {
        SUBTYPE_KINDS.contains(&self.keyword)
    }

    /// A subtype hash this module cannot reproduce.
    fn subtype_unreproducible(&self) -> bool {
        matches!(self.keyword, "List" | "Dictionary" | "DotNet")
    }
}

/// The shape of a declared type text (`Record Customer temporary`,
/// `Text[100]`, `array[10] of Text`, `Enum "Price Source Type"`), or `None` for
/// a keyword this module does not know.
pub(crate) fn parse_type(text: &str) -> Option<TypeShape> {
    let text = text.trim();
    if text.len() >= 5 && text[..5].eq_ignore_ascii_case("array") {
        return Some(TypeShape {
            keyword: "Array",
            kind: ARRAY,
            subtype_text: String::new(),
        });
    }
    let end = text
        .find(|c: char| c.is_whitespace() || c == '[')
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    let &(keyword, kind) = KINDS.iter().find(|(k, _)| k.eq_ignore_ascii_case(word))?;
    let rest = rest.trim();
    // `Text[100]`: the length is not part of the id.
    let rest = if rest.starts_with('[') {
        rest.find(']').map_or("", |i| rest[i + 1..].trim())
    } else {
        rest
    };
    // The closing keyword only, never a word of the table's name (ENG-970).
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    if words.len() > 1
        && words
            .last()
            .is_some_and(|w| w.eq_ignore_ascii_case("temporary"))
    {
        words.pop();
    }
    let subtype_text = words.join(" ");
    Some(TypeShape {
        keyword,
        kind,
        subtype_text,
    })
}

/// One parameter of a signature: its `var` flag and type.
pub(crate) struct SigParam {
    pub(crate) is_var: bool,
    pub(crate) ty: TypeShape,
}

/// The method id of a routine named `name` returning `ret` (`None`: no return
/// value) with `params`. `overloadable`: not an event publisher or subscriber.
/// `subtype_hash(i, ty)` gives parameter `i`'s object id or interface's declared
/// name (the caller resolves the reference); its `None` means the reference did
/// not resolve, and then the id is `None`, as it is for a generic or `DotNet`
/// parameter whose subtype hash counts.
pub(crate) fn method_id(
    name: &str,
    ret: Option<&TypeShape>,
    params: &[SigParam],
    overloadable: bool,
    subtype_hash: impl Fn(usize, &TypeShape) -> Option<SubtypeHash>,
) -> Option<i32> {
    let mut h = combine(
        fnv_utf16(&al_syntax::upper_identifier(name)),
        ret.map_or(0, |t| t.kind),
    );
    let with_subtypes = overloadable && params.iter().any(|p| p.ty.triggers_subtypes());
    for (i, p) in params.iter().enumerate() {
        let kind = if MASKED_KINDS.contains(&p.ty.keyword) {
            p.ty.kind & !RETURN_VALUE_BIT
        } else {
            p.ty.kind
        };
        h = combine(combine(combine(h, i as i32), i32::from(p.is_var)), kind);
        if with_subtypes {
            let sub = if p.ty.subtype_unreproducible() {
                return None;
            } else if p.ty.subtype_object_kind().is_some() || p.ty.is_interface() {
                match subtype_hash(i, &p.ty)? {
                    SubtypeHash::ObjectId(id) => id,
                    SubtypeHash::InterfaceName(n) => fnv_utf16(&n),
                }
            } else {
                1
            };
            h = combine(h, sub);
        }
    }
    Some(h)
}

/// What a parameter's subtype resolved to.
pub(crate) enum SubtypeHash {
    ObjectId(i32),
    /// The interface's declared name, as the object declares it.
    InterfaceName(String),
}

/// The method id a synthesized call names: `__alsem_mid_<n>`.
pub(crate) fn synthesized_call_id(name: &str) -> Option<i32> {
    let n = name.trim_matches('"');
    let digits = n
        .get(..12)
        .filter(|p| p.eq_ignore_ascii_case("__alsem_mid_"))
        .map(|_| &n[12..])?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(name: &str, ret: Option<&str>, params: &[(bool, &str)]) -> Option<i32> {
        let params: Vec<SigParam> = params
            .iter()
            .map(|&(is_var, t)| SigParam {
                is_var,
                ty: parse_type(t).expect("known type"),
            })
            .collect();
        let ret = ret.map(|t| parse_type(t).expect("known type"));
        method_id(name, ret.as_ref(), &params, true, |_, t| {
            Some(SubtypeHash::ObjectId(match t.subtype_text.as_str() {
                "\"Hash T\"" => 50304,
                "\"Hash Probe\"" => 50300,
                other => panic!("unexpected subtype {other}"),
            }))
        })
    }

    /// Ids alc/altool 18.0.43.1464 assigned to a probe app's methods
    /// (2026-10-28): the name is case-insensitive, a length is ignored, `var`
    /// and the return type count, and an object parameter adds its object id.
    /// A probe signature: name, return type, `(var, type)` per parameter, and
    /// the id alc gave it.
    type Probe<'a> = (&'a str, Option<&'a str>, &'a [(bool, &'a str)], i32);

    #[test]
    fn matches_alc_compiled_method_ids() {
        let cases: &[Probe] = &[
            ("A", None, &[], -981080143),
            ("a", None, &[], -981080143),
            ("B", None, &[], 2021342778),
            ("AB", None, &[], 1554881421),
            ("A", None, &[(false, "Integer")], 315586011),
            ("A", None, &[(true, "Integer")], 315585976),
            ("A", None, &[(false, "Text")], 311391703),
            ("A", None, &[(false, "Text[10]")], 311391703),
            (
                "A",
                None,
                &[(false, "Integer"), (false, "Text")],
                -1779338784,
            ),
            (
                "A",
                None,
                &[(false, "Code[20]"), (false, "Decimal")],
                2088084390,
            ),
            ("C", Some("Integer"), &[(true, "Integer")], 1626744269),
            ("c2", Some("Integer"), &[(false, "Integer")], 2081708688),
            ("D", None, &[(false, "Integer")], 413752848),
            ("E", None, &[], 742312314),
            ("F", None, &[(false, "Record \"Hash T\"")], -1627626749),
            ("G", None, &[(false, "Codeunit \"Hash Probe\"")], -594227850),
        ];
        for &(name, ret, params, want) in cases {
            assert_eq!(sig(name, ret, params), Some(want), "{name}{params:?}");
        }
    }

    /// ENG-136: ids alc 18.0.41.62505 gave methods (no parameters, no return value) whose
    /// names hold a char that `str::to_uppercase` expands (`ß` → `SS`, the ligatures, the
    /// Greek letters with a subscript iota), `ı`, `ſ`, `İ`, or one of the chars ENG-131's
    /// fold changed. alc upper-cases like .NET `ToUpperInvariant`, one char to one char;
    /// the full uppercase matched 29 of the first 132. Probe apps:
    /// `docs/superpowers/notes/eng136-probes/`.
    #[test]
    fn matches_alc_ids_for_names_with_special_case_chars() {
        let cases: &[(&str, i32)] = &[
            ("P0x\u{B5}y", 1499520015),
            ("P1x\u{DF}y", -1098931375),
            ("P2x\u{130}y", 1768434888),
            ("P3x\u{131}y", -1971029380),
            ("P4x\u{149}y", -1895051740),
            ("P5x\u{17F}y", -2018960551),
            ("P6x\u{1F0}y", -1350988810),
            ("P7x\u{345}y", -10583308),
            ("P8x\u{390}y", -36697530),
            ("P9x\u{3B0}y", 766708901),
            ("P10x\u{3C2}y", -777351868),
            ("P11x\u{3D0}y", -1250873767),
            ("P12x\u{3D1}y", 1763001348),
            ("P13x\u{3D5}y", -1363448407),
            ("P14x\u{3D6}y", 1903595748),
            ("P15x\u{3F0}y", -1302225319),
            ("P16x\u{3F1}y", 474374807),
            ("P17x\u{3F4}y", -1821219907),
            ("P18x\u{3F5}y", -1799038276),
            ("P19x\u{587}y", -189460650),
            ("P20x\u{1C80}y", 203960862),
            ("P21x\u{1C81}y", -1106677345),
            ("P22x\u{1C82}y", -726212274),
            ("P23x\u{1C83}y", -350264499),
            ("P24x\u{1C84}y", 1016159670),
            ("P25x\u{1C85}y", 1954270148),
            ("P26x\u{1C86}y", -1797174130),
            ("P27x\u{1C87}y", -958764727),
            ("P28x\u{1C88}y", -402292350),
            ("P29x\u{1E96}y", 1995846054),
            ("P30x\u{1E97}y", -1848445392),
            ("P31x\u{1E98}y", 91248315),
            ("P32x\u{1E99}y", 820262076),
            ("P33x\u{1E9A}y", -1841599738),
            ("P34x\u{1E9B}y", 1275492242),
            ("P35x\u{1E9E}y", -1568950984),
            ("P36x\u{1F50}y", -551821362),
            ("P37x\u{1F52}y", 525955320),
            ("P38x\u{1F54}y", 1845968469),
            ("P39x\u{1F56}y", -1814727019),
            ("P40x\u{1F80}y", -1459157803),
            ("P41x\u{1F81}y", 446596434),
            ("P42x\u{1F82}y", 1823941458),
            ("P43x\u{1F83}y", 1980514787),
            ("P44x\u{1F84}y", 61405601),
            ("P45x\u{1F85}y", 1268438430),
            ("P46x\u{1F86}y", 1595323923),
            ("P47x\u{1F87}y", -1844348667),
            ("P48x\u{1F88}y", 650367456),
            ("P49x\u{1F89}y", 806940753),
            ("P50x\u{1F8A}y", -905993803),
            ("P51x\u{1F8B}y", -1461496831),
            ("P52x\u{1F8C}y", -1689340801),
            ("P53x\u{1F8D}y", 699872259),
            ("P54x\u{1F8E}y", -1134611338),
            ("P55x\u{1F8F}y", -1590976312),
            ("P56x\u{1F90}y", 831479906),
            ("P57x\u{1F91}y", -375552954),
            ("P58x\u{1F92}y", -784957704),
            ("P59x\u{1F93}y", -1640252410),
            ("P60x\u{1F94}y", -2015883583),
            ("P61x\u{1F95}y", -110129346),
            ("P62x\u{1F96}y", 1718266892),
            ("P63x\u{1F97}y", -1369667575),
            ("P64x\u{1F98}y", 876711053),
            ("P65x\u{1F99}y", 2083743882),
            ("P66x\u{1F9A}y", 1267215678),
            ("P67x\u{1F9B}y", 1423788975),
            ("P68x\u{1F9C}y", 499108611),
            ("P69x\u{1F9D}y", 655681940),
            ("P70x\u{1F9E}y", 2092370373),
            ("P71x\u{1F9F}y", -1485206805),
            ("P72x\u{1FA0}y", -874854114),
            ("P73x\u{1FA1}y", -1730148820),
            ("P74x\u{1FA2}y", 470107305),
            ("P75x\u{1FA3}y", -85395724),
            ("P76x\u{1FA4}y", 1918602468),
            ("P77x\u{1FA5}y", 1762029171),
            ("P78x\u{1FA6}y", -1915405408),
            ("P79x\u{1FA7}y", 1524267182),
            ("P80x\u{1FA8}y", 1894338810),
            ("P81x\u{1FA9}y", -1845125425),
            ("P82x\u{1FAA}y", 882470807),
            ("P83x\u{1FAB}y", 1737765513),
            ("P84x\u{1FAC}y", 2122956345),
            ("P85x\u{1FAD}y", -1715645944),
            ("P86x\u{1FAE}y", -638092597),
            ("P87x\u{1FAF}y", 1267661640),
            ("P88x\u{1FB2}y", 1140355236),
            ("P89x\u{1FB3}y", -674018398),
            ("P90x\u{1FB4}y", -1994200564),
            ("P91x\u{1FB6}y", 1460657672),
            ("P92x\u{1FB7}y", -29803716),
            ("P93x\u{1FBC}y", 1732483755),
            ("P94x\u{1FBE}y", 1515082692),
            ("P95x\u{1FC2}y", -344620344),
            ("P96x\u{1FC3}y", -1215386862),
            ("P97x\u{1FC4}y", -446111544),
            ("P98x\u{1FC6}y", -871418539),
            ("P99x\u{1FC7}y", -2063368189),
            ("P100x\u{1FCC}y", 688523576),
            ("P101x\u{1FD2}y", 139504793),
            ("P102x\u{1FD3}y", -312333063),
            ("P103x\u{1FD6}y", 304375680),
            ("P104x\u{1FD7}y", 1538291922),
            ("P105x\u{1FE2}y", -400705474),
            ("P106x\u{1FE3}y", -1939924543),
            ("P107x\u{1FE4}y", 616263566),
            ("P108x\u{1FE6}y", 324005006),
            ("P109x\u{1FE7}y", -531289731),
            ("P110x\u{1FF2}y", -1842792247),
            ("P111x\u{1FF3}y", -1098673732),
            ("P112x\u{1FF4}y", 529930178),
            ("P113x\u{1FF6}y", 1691610971),
            ("P114x\u{1FF7}y", 457732680),
            ("P115x\u{1FFC}y", -305792821),
            ("P116x\u{2126}y", 1865386587),
            ("P117x\u{212A}y", -320824639),
            ("P118x\u{212B}y", -1303317202),
            ("P119x\u{FB00}y", 493320017),
            ("P120x\u{FB01}y", -198035763),
            ("P121x\u{FB02}y", -565065748),
            ("P122x\u{FB03}y", -1569786454),
            ("P123x\u{FB04}y", -1611402597),
            ("P124x\u{FB05}y", 1341960975),
            ("P125x\u{FB06}y", 1497542295),
            ("P126x\u{FB13}y", -1167899842),
            ("P127x\u{FB14}y", 1172694765),
            ("P128x\u{FB15}y", 878886087),
            ("P129x\u{FB16}y", 539260725),
            ("P130x\u{FB17}y", -336441754),
            ("PlainControl", -410633901),
            // A second probe (Fable): chars outside the BMP upper-case as one scalar, not
            // per UTF-16 unit; a titlecase digraph; `i` under a Turkish locale (the ids
            // were the same under `C.UTF-8` and `tr_TR.UTF-8`).
            ("Q0x\u{10428}y", 415392825),
            ("R0x\u{10400}y", -425549974),
            ("Q1x\u{1E922}y", -1892604769),
            ("Q2xiy", 1440971745),
            ("Q3x\u{1C5}y", 1410582552),
            ("Q4xa\u{301}y", 715742169),
            ("Q5x\u{10D0}y", 934791708),
            ("Q6x\u{16E80}y", -1815319684),
            ("Q7x\u{A7CB}y", 1941080460),
            ("Q8x\u{19B}y", 1867508640),
            ("Q9x\u{10D70}y", -1865802544),
            ("QAx\u{A7CD}y", -1786562241),
            ("QBx\u{1C8A}y", -2101833730),
            ("QCx\u{264}y", 1742658492),
        ];
        let wrong: Vec<_> = cases
            .iter()
            .filter(|&&(name, want)| sig(name, None, &[]) != Some(want))
            .map(|&(name, _)| name)
            .collect();
        assert!(wrong.is_empty(), "ids differ from alc's: {wrong:?}");
    }

    #[test]
    fn generic_parameters_with_subtypes_have_no_id() {
        let params = vec![
            SigParam {
                is_var: false,
                ty: parse_type("Record \"Hash T\"").unwrap(),
            },
            SigParam {
                is_var: false,
                ty: parse_type("List of [Text]").unwrap(),
            },
        ];
        let id = method_id("F", None, &params, true, |_, _| {
            Some(SubtypeHash::ObjectId(50304))
        });
        assert_eq!(id, None);
    }

    #[test]
    fn parses_type_texts() {
        let t = parse_type("Record Customer temporary").unwrap();
        assert_eq!((t.keyword, t.subtype_text.as_str()), ("Record", "Customer"));
        // ENG-970: a word of the table's name is no keyword.
        for (ty, table) in [
            ("Record \"My temporary table\"", "\"My temporary table\""),
            (
                "Record \"My temporary table\" temporary",
                "\"My temporary table\"",
            ),
            ("Record Temporary", "Temporary"),
        ] {
            assert_eq!(parse_type(ty).unwrap().subtype_text, table, "{ty}");
        }
        assert_eq!(parse_type("array[10] of Text").unwrap().kind, ARRAY);
        assert_eq!(parse_type("code[20]").unwrap().keyword, "Code");
        assert_eq!(parse_type("NoSuchType"), None);
        assert_eq!(synthesized_call_id("\"__alsem_mid_-42\""), Some(-42));
        assert_eq!(synthesized_call_id("Foo"), None);
    }
}
