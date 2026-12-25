//! Clean-room MEMBER-builtin catalog for Phase 3 member-call resolution.
//!
//! Sourced from `tools/gen-al-builtins/out/member_builtins.json` (AL extension
//! ms-dynamics-smb.al-18.0.2293710).  Does NOT import from
//! `crate::engine::l3::member_builtins`.
//!
//! # Usage
//!
//! ```rust,ignore
//! use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin, member_builtin_id};
//! use crate::program::resolve::receiver::FrameworkKind;
//!
//! let kind = FrameworkKind::JsonObject;
//! assert!(member_builtin(MemberCatalogKind::Framework(&kind), "add"));
//! let id = member_builtin_id(MemberCatalogKind::RecordRef, "field").unwrap();
//! assert_eq!(id.0, "RecordRef::field");
//! ```

use phf::phf_set;

use al_syntax::ir::ObjectKind;

use crate::program::resolve::edge::BuiltinId;
use crate::program::resolve::receiver::FrameworkKind;

// ---------------------------------------------------------------------------
// MemberCatalogKind
// ---------------------------------------------------------------------------

/// Discriminant passed to [`member_builtin`] and [`member_builtin_id`] to select
/// which catalog set to look up a method name against.
#[derive(Debug, Clone, Copy)]
pub enum MemberCatalogKind<'a> {
    RecordRef,
    FieldRef,
    KeyRef,
    Record,
    Framework(&'a FrameworkKind),
}

// ---------------------------------------------------------------------------
// Static phf sets — all lowercase, sourced from member_builtins.json
// ---------------------------------------------------------------------------

static RECORDREF: phf::Set<&'static str> = phf_set! {
    "addlink", "addloadfields", "arefieldsloaded", "ascending", "caption",
    "changecompany", "clearmarks", "close", "copy", "copylinks", "count",
    "countapprox", "currentcompany", "currentkey", "currentkeyindex", "delete",
    "deleteall", "deletelink", "deletelinks", "duplicate", "field", "fieldcount",
    "fieldexist", "fieldindex", "filtergroup", "find", "findfirst", "findlast",
    "findset", "fullyqualifiedname", "get", "getbysystemid", "getfilters",
    "getposition", "gettable", "getview", "hasfilter", "haslinks", "init",
    "insert", "isdirty", "isempty", "istemporary", "keycount", "keyindex",
    "loadfields", "locktable", "mark", "markedonly", "modify", "name", "next",
    "number", "open", "readconsistency", "readisolation", "readpermission",
    "recordid", "recordlevellocking", "rename", "reset", "securityfiltering",
    "setautocalcfields", "setloadfields", "setpermissionfilter", "setposition",
    "setrecfilter", "settable", "setview", "systemcreatedatno",
    "systemcreatedbyno", "systemidno", "systemmodifiedatno",
    "systemmodifiedbyno", "truncate", "writepermission"
};

static FIELDREF: phf::Set<&'static str> = phf_set! {
    "active", "calcfield", "calcsum", "caption", "class", "enumvaluecount",
    "fielderror", "getenumvaluecaption", "getenumvaluecaptionfromordinalvalue",
    "getenumvaluename", "getenumvaluenamefromordinalvalue",
    "getenumvalueordinal", "getfilter", "getrangemax", "getrangemin",
    "isenum", "isoptimizedfortextsearch", "length", "name", "number",
    "optioncaption", "optionmembers", "optionstring", "record", "relation",
    "setfilter", "setrange", "testfield", "type", "validate", "value"
};

static KEYREF: phf::Set<&'static str> = phf_set! {
    "active", "fieldcount", "fieldindex", "record"
};

static RECORD: phf::Set<&'static str> = phf_set! {
    "addlink", "addloadfields", "arefieldsloaded", "ascending", "calcfields",
    "calcsums", "changecompany", "clearmarks", "consistent", "copy",
    "copyfilter", "copyfilters", "copylinks", "count", "countapprox",
    "currentcompany", "currentkey", "delete", "deleteall", "deletelink",
    "deletelinks", "fieldactive", "fieldcaption", "fielderror", "fieldname",
    "fieldno", "filtergroup", "find", "findfirst", "findlast", "findset",
    "fullyqualifiedname", "get", "getascending", "getbysystemid", "getfilter",
    "getfilters", "getposition", "getrangemax", "getrangemin", "getview",
    "hasfilter", "haslinks", "init", "insert", "isempty", "istemporary",
    "loadfields", "locktable", "mark", "markedonly", "modify", "modifyall",
    "next", "readconsistency", "readisolation", "readpermission", "recordid",
    "recordlevellocking", "relation", "rename", "reset", "securityfiltering",
    "setascending", "setautocalcfields", "setbaseloadfields", "setcurrentkey",
    "setfilter", "setloadfields", "setpermissionfilter", "setposition",
    "setrange", "setrecfilter", "setview", "tablecaption", "tablename",
    "testfield", "transferfields", "truncate", "validate", "writepermission"
};

static JSONOBJECT: phf::Set<&'static str> = phf_set! {
    "add", "astoken", "clone", "contains", "get", "getarray", "getbiginteger",
    "getboolean", "getbyte", "getchar", "getdate", "getdatetime", "getdecimal",
    "getduration", "getinteger", "getobject", "getoption", "gettext", "gettime",
    "keys", "path", "readfrom", "readfromyaml", "remove", "replace",
    "selecttoken", "selecttokens", "values", "writeto", "writetoyaml",
    "writewithsecretsto"
};

static JSONTOKEN: phf::Set<&'static str> = phf_set! {
    "asarray", "asobject", "asvalue", "clone", "isarray", "isobject",
    "isvalue", "path", "readfrom", "selecttoken", "selecttokens", "writeto"
};

static JSONARRAY: phf::Set<&'static str> = phf_set! {
    "add", "astoken", "clone", "count", "get", "getarray", "getbiginteger",
    "getboolean", "getbyte", "getchar", "getdate", "getdatetime", "getdecimal",
    "getduration", "getinteger", "getobject", "getoption", "gettext", "gettime",
    "indexof", "insert", "path", "readfrom", "removeat", "selecttoken",
    "selecttokens", "set", "writeto"
};

static JSONVALUE: phf::Set<&'static str> = phf_set! {
    "asbiginteger", "asboolean", "asbyte", "aschar", "ascode", "asdate",
    "asdatetime", "asdecimal", "asduration", "asinteger", "asoption", "astext",
    "astime", "astoken", "clone", "isnull", "isundefined", "path", "readfrom",
    "selecttoken", "setvalue", "setvaluetonull", "setvaluetoundefined", "writeto"
};

static HTTPCLIENT: phf::Set<&'static str> = phf_set! {
    "addcertificate", "clear", "defaultrequestheaders", "delete", "get",
    "getbaseaddress", "patch", "post", "put", "send", "setbaseaddress",
    "timeout", "usedefaultnetworkwindowsauthentication", "useresponsecookies",
    "useservercertificatevalidation", "usewindowsauthentication"
};

static HTTPREQUEST: phf::Set<&'static str> = phf_set! {
    "content", "getcookie", "getcookienames", "getheaders", "getrequesturi",
    "getsecretrequesturi", "method", "removecookie", "setcookie",
    "setrequesturi", "setsecretrequesturi"
};

static HTTPRESPONSE: phf::Set<&'static str> = phf_set! {
    "content", "getcookie", "getcookienames", "headers", "httpstatuscode",
    "isblockedbyenvironment", "issuccessstatuscode", "reasonphrase"
};

static HTTPCONTENT: phf::Set<&'static str> = phf_set! {
    "clear", "getheaders", "issecretcontent", "readas", "writefrom"
};

static HTTPHEADERS: phf::Set<&'static str> = phf_set! {
    "add", "clear", "contains", "containssecret", "getsecretvalues",
    "getvalues", "keys", "remove", "tryaddwithoutvalidation"
};

static INSTREAM: phf::Set<&'static str> = phf_set! {
    "eos", "length", "position", "read", "readtext", "resetposition"
};

static OUTSTREAM: phf::Set<&'static str> = phf_set! {
    "write", "writetext"
};

static TEXTBUILDER: phf::Set<&'static str> = phf_set! {
    "append", "appendline", "capacity", "clear", "ensurecapacity", "insert",
    "length", "maxcapacity", "remove", "replace", "totext"
};

static TEXT: phf::Set<&'static str> = phf_set! {
    "contains", "convertstr", "copystr", "delchr", "delstr", "endswith",
    "incstr", "indexof", "indexofany", "insstr", "lastindexof", "lowercase",
    "maxstrlen", "padleft", "padright", "padstr", "remove", "replace",
    "selectstr", "split", "startswith", "strchecksum", "strlen", "strpos",
    "strsubstno", "substring", "tolower", "toupper", "trim", "trimend",
    "trimstart", "uppercase"
};

static BIGTEXT: phf::Set<&'static str> = phf_set! {
    "addtext", "getsubtext", "length", "read", "textpos", "write"
};

static SECRETTEXT: phf::Set<&'static str> = phf_set! {
    "isempty", "secretstrsubstno", "unwrap"
};

static LIST: phf::Set<&'static str> = phf_set! {
    "add", "addrange", "contains", "count", "get", "getrange", "indexof",
    "insert", "lastindexof", "remove", "removeat", "removerange", "reverse",
    "set"
};

static DICTIONARY: phf::Set<&'static str> = phf_set! {
    "add", "containskey", "count", "get", "keys", "remove", "set", "values"
};

static XML: phf::Set<&'static str> = phf_set! {
    "add", "addafterself", "addbeforeself", "addfirst", "addnamespace",
    "asxmlattribute", "asxmlcdata", "asxmlcomment", "asxmldeclaration",
    "asxmldocument", "asxmldocumenttype", "asxmlelement", "asxmlnode",
    "asxmlprocessinginstruction", "asxmltext", "attributes", "count", "create",
    "createnamespacedeclaration", "encoding", "get", "getchildelements",
    "getchildnodes", "getdata", "getdeclaration", "getdescendantelements",
    "getdescendantnodes", "getdocument", "getdocumenttype", "getinternalsubset",
    "getname", "getnamespaceofprefix", "getparent", "getprefixofnamespace",
    "getpublicid", "getroot", "getsystemid", "gettarget", "hasattributes",
    "haselements", "hasnamespace", "innertext", "innerxml", "isempty",
    "isnamespacedeclaration", "isxmlattribute", "isxmlcdata", "isxmlcomment",
    "isxmldeclaration", "isxmldocument", "isxmldocumenttype", "isxmlelement",
    "isxmlprocessinginstruction", "isxmltext", "localname", "lookupnamespace",
    "lookupprefix", "name", "nametable", "namespaceprefix", "namespaceuri",
    "popscope", "preservewhitespace", "pushscope", "readfrom", "remove",
    "removeall", "removeallattributes", "removeattribute", "removenodes",
    "removenamespace", "replacenodes", "replacewith", "selectnodes",
    "selectsinglenode", "set", "setattribute", "setdata", "setdeclaration",
    "setinternalsubset", "setname", "setpublicid", "setsystemid", "settarget",
    "standalone", "value", "version", "writeto"
};

static DATE: phf::Set<&'static str> = phf_set! {
    "day", "dayofweek", "month", "totext", "weekno", "year"
};

static DATETIME: phf::Set<&'static str> = phf_set! {
    "date", "time", "totext"
};

static TIME: phf::Set<&'static str> = phf_set! {
    "hour", "millisecond", "minute", "second", "totext"
};

static DURATION: phf::Set<&'static str> = phf_set! {
    "totext"
};

static GUID: phf::Set<&'static str> = phf_set! {
    "createguid", "createsequentialguid", "totext"
};

static BLOB: phf::Set<&'static str> = phf_set! {
    "createinstream", "createoutstream", "export", "hasvalue", "import",
    "length"
};

static MEDIA: phf::Set<&'static str> = phf_set! {
    "count", "exportfile", "exportstream", "findorphans", "hasvalue",
    "importfile", "importstream", "insert", "item", "mediaid", "remove"
};

static NOTIFICATION: phf::Set<&'static str> = phf_set! {
    "addaction", "getdata", "hasdata", "id", "message", "recall", "scope",
    "send", "setdata"
};

static ERRORINFO: phf::Set<&'static str> = phf_set! {
    "addaction", "addnavigationaction", "callstack", "collectible",
    "controlname", "create", "customdimensions", "dataclassification",
    "detailedmessage", "errortype", "fieldno", "message", "pageno", "recordid",
    "systemid", "tableid", "title", "verbosity"
};

static RECORDID: phf::Set<&'static str> = phf_set! {
    "getrecord", "tableno"
};

static MODULEINFO: phf::Set<&'static str> = phf_set! {
    "appversion", "dataversion", "dependencies", "id", "name", "packageid",
    "publisher"
};

static DATATRANSFER: phf::Set<&'static str> = phf_set! {
    "addconstantvalue", "adddestinationfilter", "addfieldvalue", "addjoin",
    "addsourcefilter", "copyfields", "copyrows", "settables", "updateauditfields"
};

static SESSIONSETTINGS: phf::Set<&'static str> = phf_set! {
    "company", "init", "languageid", "localeid", "profileappid", "profileid",
    "profilesystemscope", "requestsessionupdate", "timezone"
};

static FILTERPAGEBUILDER: phf::Set<&'static str> = phf_set! {
    "addfield", "addfieldno", "addrecord", "addrecordref", "addtable", "count",
    "getview", "name", "pagecaption", "runmodal", "setview"
};

static FILE: phf::Set<&'static str> = phf_set! {
    "close", "copy", "create", "createinstream", "createoutstream",
    "createtempfile", "download", "downloadfromstream", "erase", "exists",
    "getstamp", "ispathtemporary", "len", "name", "open", "pos", "read",
    "rename", "seek", "setstamp", "textmode", "trunc", "upload",
    "uploadintostream", "view", "viewfromstream", "write", "writemode"
};

static FILEUPLOAD: phf::Set<&'static str> = phf_set! {
    "createinstream", "filename"
};

static NUMBERSEQUENCE: phf::Set<&'static str> = phf_set! {
    "current", "delete", "exists", "insert", "next", "range", "restart"
};

static VERSION: phf::Set<&'static str> = phf_set! {
    "build", "create", "major", "minor", "revision", "totext"
};

/// A report's `RequestOptionsPage`: MS Learn `requestpage-data-type`, "Instance
/// methods" (S9.0e).
static REQUEST_PAGE: phf::Set<&'static str> = phf_set! {
    "activate", "caption", "close", "editable", "lookupmode", "objectid", "saverecord",
    "setselectionfilter", "update"
};

/// `ProductName` static methods: MS Learn `productname-data-type` (S9.0e).
static PRODUCTNAME: phf::Set<&'static str> = phf_set! {
    "full", "marketing", "short"
};

/// XmlPort instance methods (`currXMLport` and an `XmlPort "X"` variable): MS Learn
/// `xmlport-data-type`, "Instance methods" (S9.0e).
static XMLPORT_INSTANCE: phf::Set<&'static str> = phf_set! {
    "break", "breakunbound", "currentpath", "export", "fielddelimiter",
    "fieldseparator", "filename", "import", "importfile", "quit", "recordseparator",
    "run", "setdestination", "setsource", "settableview", "skip", "tableseparator",
    "textencoding"
};

/// `Integer` / `BigInteger` / `Decimal` / `Boolean` / `Byte` instance methods: only
/// `ToText` (MS Learn `integer-data-type`, `decimal-data-type`, `boolean-data-type`,
/// `biginteger-totext-method`, `byte-totext-method`).
static SCALAR: phf::Set<&'static str> = phf_set! {
    "totext"
};

static DIALOG: phf::Set<&'static str> = phf_set! {
    "close", "confirm", "error", "hidesubsequentdialogs", "loginternalerror",
    "message", "open", "strmenu", "update"
};

static PAGE_INSTANCE: phf::Set<&'static str> = phf_set! {
    "activate", "cancelbackgroundtask", "caption", "close", "editable",
    "enqueuebackgroundtask", "getbackgroundparameters", "getrecord",
    "lookupmode", "objectid", "promptmode", "run", "runmodal", "saverecord",
    "setbackgroundtaskresult", "setrecord", "setselectionfilter",
    "settableview", "update"
};

static REPORT_INSTANCE: phf::Set<&'static str> = phf_set! {
    "break", "createtotals", "defaultlayout", "excellayout", "execute",
    "formatregion", "isreadonly", "language", "newpage", "newpageperrecord",
    "objectid", "pageno", "papersource", "preview", "print",
    "printonlyifdetail", "quit", "rdlclayout", "run", "runmodal",
    "runrequestpage", "saveas", "saveasexcel", "saveashtml", "saveaspdf",
    "saveasword", "saveasxml", "settableview", "showoutput", "skip",
    "targetformat", "totalscausedby", "userequestpage",
    "validateandpreparelayout", "wordlayout", "wordxmlpart"
};

/// INSTANCE methods of the `Query` data type, per MS Learn's "Query data type"
/// reference (retrieved 2026-09-13). Reached only via a variable's DECLARED
/// object type (`V: Query "Name"`) — `object_instance_framework_kind` maps
/// `ObjectKind::Query` here; there is no `CurrQuery` receiver-name singleton.
///
/// The page also lists five STATIC overloads (`SaveAsCsv`/`SaveAsJson`/
/// `SaveAsXml` on the `Query` TYPE). Those are a different receiver surface and
/// are deliberately NOT modelled — no measured population, and the doctrine here
/// is to measure a population before building for it.
///
/// None of these dispatch into user code (they execute a platform query), so
/// none belongs in `ENTRY_DISPATCH_BUILTIN_IDS` — see that const's doc, which
/// is where the reasoning for excluding Query from the ENTRY-DISPATCH list was
/// mistaken for a reason to give Query no catalog at all.
static QUERY_INSTANCE: phf::Set<&'static str> = phf_set! {
    "close", "columncaption", "columnname", "columnno", "getfilter",
    "getfilters", "open", "read", "saveascsv", "saveasjson", "saveasxml",
    "securityfiltering", "setfilter", "setrange", "topnumberofrows"
};

static SESSION: phf::Set<&'static str> = phf_set! {
    "applicationarea", "applicationidentifier", "bindsubscription",
    "currentclienttype", "currentexecutionmode", "defaultclienttype",
    "enableverbosetelemetry", "getcurrentmoduleexecutioncontext",
    "getexecutioncontext", "getmoduleexecutioncontext", "issessionactive",
    "logauditmessage", "logmessage", "logsecurityaudit", "sendtracetag",
    "setdocumentservicetoken", "startsession", "stopsession",
    "unbindsubscription"
};

static NAVAPP: phf::Set<&'static str> = phf_set! {
    "deletearchivedata", "getarchiverecordref", "getarchiveversion",
    "getcallercallstackmoduleinfos", "getcallermoduleinfo",
    "getcurrentmoduleinfo", "getmoduleinfo", "getresource",
    "getresourceasjson", "getresourceastext", "isentitled", "isinstalling",
    "isunlicensed", "listresources", "loadpackagedata", "restorearchivedata"
};

static DATABASE: phf::Set<&'static str> = phf_set! {
    "alterkey", "changeuserpassword", "checklicensefile", "commit",
    "companyname", "copycompany", "currenttransactiontype",
    "datafileinformation", "exportdata", "getdefaulttableconnection",
    "hastableconnection", "importdata", "isinwritetransaction",
    "lastusedrowversion", "locktimeout", "locktimeoutduration",
    "minimumactiverowversion", "registertableconnection", "sid",
    "selectlatestversion", "serialnumber", "serviceinstanceid", "sessionid",
    "setdefaulttableconnection", "setuserpassword", "tenantid",
    "unregistertableconnection", "userid", "usersecurityid"
};

static ISOLATED_STORAGE: phf::Set<&'static str> = phf_set! {
    "contains", "delete", "get", "set", "setencrypted"
};

static TASKSCHEDULER: phf::Set<&'static str> = phf_set! {
    "cancreatetask", "canceltask", "createtask", "settaskready", "taskexists"
};

static SYSTEM: phf::Set<&'static str> = phf_set! {
    "abs", "applicationpath", "arraylen", "calcdate", "canloadtype",
    "captionclasstranslate", "clear", "clearall", "clearcollectederrors",
    "clearlasterror", "closingdate", "codecoverageinclude", "codecoverageload",
    "codecoveragelog", "codecoveragerefresh", "compressarray", "copyarray",
    "copystream", "createdatetime", "createencryptionkey", "createguid",
    "currentdatetime", "dmy2date", "dt2date", "dt2time", "dwy2date",
    "dati2variant", "date2dmy", "date2dwy", "decrypt", "deleteencryptionkey",
    "encrypt", "encryptionenabled", "encryptionkeyexists", "evaluate",
    "exportencryptionkey", "exportobjects", "format", "getcollectederrors",
    "getdocumenturl", "getdotnettype", "getlasterrorcallstack",
    "getlasterrorcode", "getlasterrorobject", "getlasterrortext", "geturl",
    "globallanguage", "guiallowed", "hascollectederrors", "hyperlink",
    "importencryptionkey", "importobjects", "importstreamwithurlaccess",
    "iscollectingerrors", "isnull", "isnullguid", "isservicetier",
    "normaldate", "power", "random", "randomize", "round", "rounddatetime",
    "sleep", "temporarypath", "time", "today", "variant2date", "variant2time",
    "windowslanguage", "workdate"
};

static COMPANY_PROPERTY: phf::Set<&'static str> = phf_set! {
    "displayname", "id", "urlname"
};

static SESSION_INFORMATION: phf::Set<&'static str> = phf_set! {
    "aitokensused", "callstack", "sqlrowsread", "sqlstatementsexecuted"
};

/// Enum VALUE-instance surface (Task 4, receiver-closure-and-arg-increments
/// plan — the SPLIT-catalog round-2 closer). Callable on an enum VALUE: a
/// declared `Enum "X"`-typed var/field, or an enum-value-literal chain
/// (`X::Y`) — `ReceiverType::EnumType`.
///
/// Provenance: MS Learn `enum-data-type` (fetched 2026-07-04), "Instance
/// methods" table — `AsInteger()` ("Get the enum value as an integer
/// value"), `Names()` ("Gets the value names"), `Ordinals()` ("Gets the
/// ordinal numbers/ID's for the values"). `FromInteger` is DELIBERATELY
/// ABSENT here — MS Learn lists it under "Static methods" only (see
/// `ENUM_TYPE_STATIC` below); converting FROM an integer produces a NEW enum
/// value and needs no existing value to invoke it against.
static ENUM_VALUE: phf::Set<&'static str> = phf_set! {
    "asinteger", "names", "ordinals"
};

/// Enum TYPE-static surface (Task 4). Callable on the enum TYPE reference
/// itself: `Enum::"Type"` (`ReceiverType::EnumTypeStatic`, an
/// `ExprKind::QualifiedEnum` whose `enum_type` is the literal `Enum` keyword)
/// or a bare (quoted or not) enum-type-name receiver that passed the
/// programmatic collision rule.
///
/// Provenance: MS Learn `enum-data-type` (fetched 2026-07-04), "Static
/// methods" table — `FromInteger(Integer)` ("Returns an enum with the
/// integer value"; its own doc page's syntax example is literally
/// `Enum::YesNo.FromInteger(10)`, the type-reference-receiver shape). `Names`
/// and `Ordinals` are ALSO real on this surface — confirmed by production AL
/// (`Enum::"CDO Module Type".Ordinals()`, real CDO sites, `Codeunit 6175279`
/// and `Codeunit 6175317`) even though MS Learn's own
/// "instance methods" categorization would suggest otherwise: AL resolves
/// these purely by STATIC TYPE (no real object-instance dispatch), so the
/// enum-enumeration pair (`Names`/`Ordinals`, always documented together,
/// same "gets ... for/of the values" wording) is callable via EITHER
/// receiver shape identically — only `AsInteger`/`FromInteger` are
/// receiver-shape-specific (one needs an existing value to convert, the
/// other produces one). `AsInteger` is DELIBERATELY ABSENT here (round-2
/// closer, BINDING: "AsInteger is VALUE-surface... not TYPE-surface") — a
/// bare TYPE reference carries no specific value to convert, and no CDO
/// grounding contradicts excluding it.
static ENUM_TYPE_STATIC: phf::Set<&'static str> = phf_set! {
    "frominteger", "names", "ordinals"
};

// ---------------------------------------------------------------------------
// Private framework lookup
// ---------------------------------------------------------------------------

/// Return `true` if `method_lc` is a known member method for `fk`.
///
/// `ControlAddIn` is NOT a `FrameworkKind` variant (receiver-closure plan,
/// Task 1) — it moved to a dedicated `ReceiverType::ControlAddIn { name_lc,
/// surface }`, since (unlike every kind here) its member surface must be
/// gated on the SPECIFIC addin's declared procedures, not a single uniform
/// catalog. See `receiver::resolve_control_addin_receiver` and
/// `resolver::resolve_member_with_args`'s `ReceiverType::ControlAddIn` arm.
fn framework_lookup(fk: &FrameworkKind, method_lc: &str) -> bool {
    framework_set(fk).is_some_and(|s| s.contains(method_lc))
}

/// The member set of `fk`; `None` for `Other` (unknown/programmatic type — not
/// in catalog).
fn framework_set(fk: &FrameworkKind) -> Option<&'static phf::Set<&'static str>> {
    Some(match fk {
        FrameworkKind::JsonObject => &JSONOBJECT,
        FrameworkKind::JsonToken => &JSONTOKEN,
        FrameworkKind::JsonArray => &JSONARRAY,
        FrameworkKind::JsonValue => &JSONVALUE,
        FrameworkKind::HttpClient => &HTTPCLIENT,
        FrameworkKind::HttpRequestMessage => &HTTPREQUEST,
        FrameworkKind::HttpResponseMessage => &HTTPRESPONSE,
        FrameworkKind::HttpContent => &HTTPCONTENT,
        FrameworkKind::HttpHeaders => &HTTPHEADERS,
        FrameworkKind::InStream => &INSTREAM,
        FrameworkKind::OutStream => &OUTSTREAM,
        FrameworkKind::TextBuilder => &TEXTBUILDER,
        FrameworkKind::Text => &TEXT,
        FrameworkKind::BigText => &BIGTEXT,
        FrameworkKind::SecretText => &SECRETTEXT,
        FrameworkKind::List => &LIST,
        FrameworkKind::Dictionary => &DICTIONARY,
        FrameworkKind::Xml => &XML,
        FrameworkKind::Date => &DATE,
        FrameworkKind::DateTime => &DATETIME,
        FrameworkKind::Time => &TIME,
        FrameworkKind::Duration => &DURATION,
        FrameworkKind::Guid => &GUID,
        FrameworkKind::Blob => &BLOB,
        FrameworkKind::Media => &MEDIA,
        FrameworkKind::Notification => &NOTIFICATION,
        FrameworkKind::ErrorInfo => &ERRORINFO,
        FrameworkKind::RecordId => &RECORDID,
        FrameworkKind::ModuleInfo => &MODULEINFO,
        FrameworkKind::DataTransfer => &DATATRANSFER,
        FrameworkKind::SessionSettings => &SESSIONSETTINGS,
        FrameworkKind::FilterPageBuilder => &FILTERPAGEBUILDER,
        FrameworkKind::File => &FILE,
        FrameworkKind::FileUpload => &FILEUPLOAD,
        FrameworkKind::NumberSequence => &NUMBERSEQUENCE,
        FrameworkKind::Version => &VERSION,
        FrameworkKind::Scalar => &SCALAR,
        FrameworkKind::Dialog => &DIALOG,
        FrameworkKind::PageInstance => &PAGE_INSTANCE,
        FrameworkKind::ReportInstance => &REPORT_INSTANCE,
        FrameworkKind::XmlPortInstance => &XMLPORT_INSTANCE,
        FrameworkKind::RequestPage => &REQUEST_PAGE,
        FrameworkKind::QueryInstance => &QUERY_INSTANCE,
        FrameworkKind::Session => &SESSION,
        FrameworkKind::NavApp => &NAVAPP,
        FrameworkKind::Database => &DATABASE,
        FrameworkKind::IsolatedStorage => &ISOLATED_STORAGE,
        FrameworkKind::TaskScheduler => &TASKSCHEDULER,
        FrameworkKind::System => &SYSTEM,
        FrameworkKind::CompanyProperty => &COMPANY_PROPERTY,
        FrameworkKind::SessionInformation => &SESSION_INFORMATION,
        FrameworkKind::ProductName => &PRODUCTNAME,
        FrameworkKind::Enum => &ENUM_VALUE,
        FrameworkKind::EnumTypeStatic => &ENUM_TYPE_STATIC,
        FrameworkKind::Other(_) => return None,
    })
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Return `true` if `method_lc` (already lowercased) is a known builtin method
/// for the given `kind`.
pub fn member_builtin(kind: MemberCatalogKind<'_>, method_lc: &str) -> bool {
    match kind {
        MemberCatalogKind::RecordRef => RECORDREF.contains(method_lc),
        MemberCatalogKind::FieldRef => FIELDREF.contains(method_lc),
        MemberCatalogKind::KeyRef => KEYREF.contains(method_lc),
        MemberCatalogKind::Record => RECORD.contains(method_lc),
        MemberCatalogKind::Framework(fk) => framework_lookup(fk, method_lc),
    }
}

/// Return `Some(BuiltinId)` if `method_lc` (already lowercased) is a known
/// builtin method for the given `kind`, otherwise `None`.
///
/// The `BuiltinId` string is `"{Prefix}::{method_lc}"` where `Prefix` is:
/// - `"RecordRef"` / `"FieldRef"` / `"KeyRef"` / `"Record"` for those kinds.
/// - `format!("{fk:?}")` for `Framework(fk)` (e.g. `"JsonObject"`, `"HttpClient"`).
pub fn member_builtin_id(kind: MemberCatalogKind<'_>, method_lc: &str) -> Option<BuiltinId> {
    if !member_builtin(kind, method_lc) {
        return None;
    }
    let prefix = match kind {
        MemberCatalogKind::RecordRef => "RecordRef".to_string(),
        MemberCatalogKind::FieldRef => "FieldRef".to_string(),
        MemberCatalogKind::KeyRef => "KeyRef".to_string(),
        MemberCatalogKind::Record => "Record".to_string(),
        MemberCatalogKind::Framework(fk) => format!("{fk:?}"),
    };
    Some(BuiltinId(format!("{prefix}::{method_lc}")))
}

/// ENG-464 (sol review10): whether builtin `b` is a `Media` / `MediaSet` member
/// ([`MEDIA`], one catalog kind) that imports into the Tenant Media table, a
/// database write that is not the record's. Measured on BC 28.4
/// (`tests/bc-probes/eng232-p1`, RESULTS.tsv): `Media.ImportStream` on a record
/// not inserted opens a write transaction (Wtx08; the same Blob work without
/// the import opens none, Wtx09) and a checked `Codeunit.Run` after it fails
/// (Run12). `ImportFile` and the `MediaSet` imports write the same table (not
/// measured on their own). `MediaSet.Insert` / `Remove` change the Tenant Media
/// Set, another table: [`builtin_write_txn_class`].
pub fn builtin_imports_media(b: &BuiltinId) -> bool {
    b.0.strip_prefix("Media::")
        .is_some_and(|m| matches!(m, "importstream" | "importfile"))
}

/// ENG-464: what a builtin does to the write transaction, so the pending-write
/// rule can tell a call it has read from one it has not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteTxnClass {
    /// Runs no AL code and touches no database table: a value type, a pure
    /// function, the client, the network, telemetry, an in-memory setting. A
    /// builtin that makes the platform raise an event (the `... Triggers`
    /// codeunits: `UI Helper Triggers`, `Filter Helper Triggers`, `Reporting
    /// Triggers`, …) or run an object's triggers runs subscribers' AL, so it is
    /// never here (sol review12).
    NoAlCodeNoDatabase,
    /// A `Record` / `RecordRef` / `FieldRef` member ENG-479 classes
    /// ([`crate::record_ops::record_builtin_access`]): a read, a lock or no access,
    /// or a write the call's record operation stands for.
    Record,
    /// A write the engine emits as its own fact: an IsolatedStorage write, a Media
    /// import (its Tenant Media record operation), `Commit` (ends the transaction).
    ModelledWrite,
    /// Anything else: it may open a write transaction no fact stands for.
    Unmodelled,
}

/// ENG-464 (owner's rule via the orchestrator, 2026-12-07; sol review11): the
/// write-transaction class of builtin `b`, the ONE home of it. `None` is a
/// builtin with no class (`builtin_write_txn_class_is_total` holds every catalog
/// entry classed); a reader takes it as [`WriteTxnClass::Unmodelled`]
/// ([`builtin_may_open_unmodelled_write_txn`]). Known is earned per class; the
/// default is unknown. A doubtful kind or method is `Unmodelled`.
///
/// Measured on BC 28.4 (`tests/bc-probes/eng232-p1`, RESULTS.tsv): the Record
/// rows (ENG-479), IsolatedStorage writes, `Media.ImportStream` (Wtx08, Run12),
/// Blob stream work opens none (Wtx09). The rest is classed by its documented
/// meaning; `MediaSet.Insert` / `Remove`, `DataTransfer` and the rest of
/// `Unmodelled` are not measured.
///
/// A bare global builtin (no `::`) takes the class of the same name on
/// `System`, `Dialog`, `Database`, `Text` or `Session` (the kinds callable bare),
/// in that order; any other bare name is `Unmodelled`.
pub fn builtin_write_txn_class(b: &BuiltinId) -> Option<WriteTxnClass> {
    match b.0.split_once("::") {
        Some((kind, method)) => kind_write_txn_class(kind, method),
        None => ["System", "Dialog", "Database", "Text", "Session"]
            .iter()
            .filter(|k| framework_kind_of_prefix(k).is_some_and(|fk| framework_lookup(&fk, &b.0)))
            .find_map(|k| kind_write_txn_class(k, &b.0))
            .or(Some(WriteTxnClass::Unmodelled)),
    }
}

/// ENG-464: whether a call of builtin `b` with arguments `args` (the call site's
/// `argument_infos`) may open a write transaction no fact stands for: class
/// [`WriteTxnClass::Unmodelled`], no class, or a `Record` / `RecordRef` call whose arguments
/// take locks ([`crate::record_ops::record_call_may_open_unmodelled_write_txn`], sol
/// review15-19). In dependency code such a call stays unknown code, as master read every
/// dependency call (`pending_writes::unknown_code_sites`); workspace code reads it as master
/// did.
pub fn builtin_may_open_unmodelled_write_txn(
    b: &BuiltinId,
    args: &[crate::program::body::features::PExpressionInfo],
) -> bool {
    builtin_write_txn_class(b).is_none_or(|c| c == WriteTxnClass::Unmodelled)
        || b.0.split_once("::").is_some_and(|(kind, m)| {
            matches!(kind, "Record" | "RecordRef")
                && crate::record_ops::record_call_may_open_unmodelled_write_txn(m, args)
        })
}

/// ENG-679: whether a call of builtin `b` may write a table no operation fact stands for, by
/// the kind rules of [`builtin_write_txn_class`] (class [`WriteTxnClass::Unmodelled`], or no
/// class): `DataTransfer.CopyFields`, an XmlPort import, a `Media` insert, a .NET or control
/// add-in call. Not [`builtin_may_open_unmodelled_write_txn`]'s `Record` / `RecordRef` lock
/// clause (`FindSet(true)` or `ReadIsolation` take locks on a known table and write none), and
/// not the builtins that are `Unmodelled` only for the AL they hand over, a test handler's
/// ([`TEST_HANDLERS`]: `Message`, `Confirm`) or a platform event's subscribers
/// ([`BUILTINS_RAISING_PLATFORM_EVENTS`]: `Round`). That AL is code, reached by no edge yet:
/// ENG-691.
pub fn builtin_may_write_unmodelled_table(b: &BuiltinId) -> bool {
    let id = qualified_builtin_id(b);
    let hands_over = BUILTINS_RAISING_PLATFORM_EVENTS
        .iter()
        .any(|(x, _)| *x == id)
        || TEST_HANDLERS
            .iter()
            .any(|(_, ids)| ids.contains(&id.as_str()));
    !hands_over && builtin_write_txn_class(b).is_none_or(|c| c == WriteTxnClass::Unmodelled)
}

/// The `Kind::method` spelling of builtin `b`: a bare global name takes the first of the
/// bare-callable kinds that has it (as [`builtin_write_txn_class`] reads it); any other id is
/// itself.
fn qualified_builtin_id(b: &BuiltinId) -> String {
    match b.0.split_once("::") {
        Some(_) => b.0.clone(),
        None => ["System", "Dialog", "Database", "Text", "Session"]
            .iter()
            .find(|k| framework_kind_of_prefix(k).is_some_and(|fk| framework_lookup(&fk, &b.0)))
            .map_or_else(|| b.0.clone(), |k| format!("{k}::{}", b.0)),
    }
}

/// The bare-callable kinds [`builtin_write_txn_class`] looks a global name up in.
fn framework_kind_of_prefix(prefix: &str) -> Option<FrameworkKind> {
    Some(match prefix {
        "System" => FrameworkKind::System,
        "Dialog" => FrameworkKind::Dialog,
        "Database" => FrameworkKind::Database,
        "Text" => FrameworkKind::Text,
        "Session" => FrameworkKind::Session,
        _ => return None,
    })
}

/// ENG-464 (sol review12): the builtins that make the platform raise an event of
/// one of its `... Triggers` codeunits, with the event, so their subscribers'
/// AL runs inside the call: always [`WriteTxnClass::Unmodelled`], read before
/// the per-kind table. The ONE list of them: the engine's other home of
/// platform events, `program::model::global_triggers`, covers only codeunit
/// 2000000002 "Global Triggers", raised by record writes (the Record class).
///
/// Source: the platform codeunits' declarations in the loaded System
/// Application (`System Codeunits/Triggers/*.Codeunit.al`: `UI Helper Triggers`,
/// `Filter Helper Triggers`, `Reporting Triggers`, `System Action Triggers`,
/// `Company Triggers`, `Version Triggers`, `Environment Triggers`, `Upgrade
/// Triggers`, `Extension Triggers`, `User Triggers`, `Feature Management
/// Triggers`, `Smartlist Designer Triggers`) and their subscribers there
/// (`CaptionClassImpl`, `AutoFormatImpl`, `LanguageImpl`). The other events
/// are raised by the client, login, install, upgrade or a report or page run,
/// never by a catalog builtin outside the `Unmodelled` kinds. "(doubtful)":
/// the builtin is not known to raise it.
///
/// ENG-691 (BC 28.4 probe): `GlobalLanguage` and `WindowsLanguage` raise nothing, so they left
/// the list. The edges to the subscribers come from their own table,
/// [`PLATFORM_EVENT_EDGES`]: this list only classes the write transaction (and ENG-679's
/// `hands_over`), so `Record.SetFilter`, which raises a filter event too, stays off it (on it,
/// every `SetFilter` would open an unmodelled write transaction).
pub const BUILTINS_RAISING_PLATFORM_EVENTS: &[(&str, &str)] = &[
    (
        "System::captionclasstranslate",
        "UI Helper Triggers.CaptionClassTranslate",
    ),
    (
        "System::round",
        "UI Helper Triggers.GetDefaultRoundingPrecision (no precision given)",
    ),
    (
        "FieldRef::setfilter",
        "Filter Helper Triggers.Make*Filter, a filter with a `%` token",
    ),
    (
        "FilterPageBuilder::runmodal",
        "Filter Helper Triggers.Make*Filter, the filter page's typed filters",
    ),
    (
        "ReportInstance::defaultlayout",
        "Reporting Triggers.HasCustomLayout / SelectReportLayoutCode (doubtful)",
    ),
    (
        "ReportInstance::excellayout",
        "Reporting Triggers.FetchReportLayoutByCode (doubtful)",
    ),
    (
        "ReportInstance::rdlclayout",
        "Reporting Triggers.FetchReportLayoutByCode (doubtful)",
    ),
    (
        "ReportInstance::wordlayout",
        "Reporting Triggers.FetchReportLayoutByCode (doubtful)",
    ),
    (
        "ReportInstance::wordxmlpart",
        "Reporting Triggers.FetchReportLayoutByCode (doubtful)",
    ),
    (
        "ReportInstance::validateandpreparelayout",
        "Reporting Triggers.SelectReportLayoutCode / FetchReportLayoutByCode (doubtful)",
    ),
];

/// The AL test handlers, the ONE home of them: each handler attribute
/// (lowercase) with the builtins whose call the test runner hands to a
/// procedure carrying it, so the procedure's AL runs inside the call (sol
/// review13). `analysis::is_framework_invocation_attribute` reads the attribute
/// names (a handler is never unused); [`builtin_write_txn_class`] classes every
/// intercepted builtin `Unmodelled`. `test_coverage` follows a test's
/// `HandlerFunctions` by name and needs no kinds.
pub const TEST_HANDLERS: &[(&str, &[&str])] = &[
    ("confirmhandler", &["Dialog::confirm"]),
    ("messagehandler", &["Dialog::message"]),
    ("strmenuhandler", &["Dialog::strmenu"]),
    ("pagehandler", &["PageInstance::run"]),
    ("modalpagehandler", &["PageInstance::runmodal"]),
    (
        "reporthandler",
        &[
            "ReportInstance::run",
            "ReportInstance::runmodal",
            "ReportInstance::execute",
            "ReportInstance::print",
            "ReportInstance::saveas",
            "ReportInstance::saveasexcel",
            "ReportInstance::saveashtml",
            "ReportInstance::saveaspdf",
            "ReportInstance::saveasword",
            "ReportInstance::saveasxml",
        ],
    ),
    (
        "requestpagehandler",
        &[
            "ReportInstance::run",
            "ReportInstance::runmodal",
            "ReportInstance::runrequestpage",
        ],
    ),
    ("sendnotificationhandler", &["Notification::send"]),
    ("recallnotificationhandler", &["Notification::recall"]),
    (
        "sessionsettingshandler",
        &["SessionSettings::requestsessionupdate"],
    ),
    ("filterpagehandler", &["FilterPageBuilder::runmodal"]),
    ("hyperlinkhandler", &["System::hyperlink"]),
    // `recref_alias` keeps `HttpClient` off its safe types for this handler.
    (
        "httpclienthandler",
        &[
            "HttpClient::send",
            "HttpClient::get",
            "HttpClient::post",
            "HttpClient::put",
            "HttpClient::delete",
            "HttpClient::patch",
        ],
    ),
];

/// Whether lowercase attribute `name` is one of [`TEST_HANDLERS`].
pub fn is_test_handler_attribute(name: &str) -> bool {
    TEST_HANDLERS.iter().any(|(a, _)| *a == name)
}

/// ENG-691: the handlers `test` runs, the ONE home of the binding. A `[Test]` routine's
/// `[HandlerFunctions('A,B')]` names, folded, each bound to the routines of the SAME object
/// (`obj`, the test's own) of that name that carry a [`TEST_HANDLERS`] attribute (any kind: the
/// list does not say which UI call a name is for). A name with no such routine binds nothing
/// (the runner fails the test, "UI handlers were not executed"). The test runner fails a test
/// whose named handler never ran (BC 28.4 probe P1), so each bound handler runs in a passing
/// test. Returns the first `HandlerFunctions` argument (the edge's site) and the indexes of
/// the bound routines in `obj.routines`; `None` for a routine that is no test or binds none.
///
/// ENG-714: `impact_graph`'s `testHandler` edges (and with them the up relation) and
/// `l5::test_coverage` (through the engine's `test-handler` edges) read this binding too.
pub fn bound_test_handlers(
    file: &al_syntax::ir::AlFile,
    obj: &al_syntax::ir::ObjectDecl,
    test: &al_syntax::ir::RoutineDecl,
) -> Option<(al_syntax::ir::ExprId, Vec<usize>)> {
    if !test
        .attributes
        .iter()
        .any(|a| a.eq_ignore_ascii_case("test"))
    {
        return None;
    }
    let mut site = None;
    let mut names: Vec<String> = Vec::new();
    for a in test
        .attributes_parsed
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case("handlerfunctions"))
    {
        let Some(list) = crate::program::impact_graph::facts::first_string_arg(file, a) else {
            continue;
        };
        site = site.or(a.args.first().copied());
        names.extend(crate::program::impact_graph::facts::handler_names(&list));
    }
    let bound: Vec<usize> = obj
        .routines
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            let name = crate::program::resolve::receiver::unquote_identifier(&r.name);
            names
                .iter()
                .any(|n| al_syntax::eq_fold_identifier(&name, n))
                && r.attributes
                    .iter()
                    .any(|a| is_test_handler_attribute(&a.to_ascii_lowercase()))
                // Review r1 (2): only a handler some build of the test also declares.
                && builds_may_meet(test.preproc_context(), r.preproc_context())
        })
        .map(|(i, _)| i)
        .collect();
    Some((site?, bound)).filter(|(_, b)| !b.is_empty())
}

/// Whether two declarations' build contexts (`RoutineDecl::preproc_context`: `(symbol,
/// defined)` entries) can hold in one build: no symbol is required defined by one and undefined
/// by the other. An opaque entry (a named arm set, `build::survivor_context`) never
/// contradicts: the safe side is to bind.
fn builds_may_meet(a: &[(String, bool)], b: &[(String, bool)]) -> bool {
    !a.iter()
        .any(|(s, v)| b.iter().any(|(t, w)| s == t && v != w))
}

/// ENG-691: `UI Helper Triggers`, the platform codeunit whose events `Round` and
/// `CaptionClassTranslate` raise (Microsoft System, `System Codeunits/Triggers`).
pub const UI_HELPER_TRIGGERS: i64 = 2_000_000_004;
/// ENG-691: `Filter Helper Triggers`, whose `Make*Filter` events a filter's `%` token raises.
pub const FILTER_HELPER_TRIGGERS: i64 = 2_000_000_007;

/// When a builtin of [`PLATFORM_EVENT_EDGES`] raises its event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaiseWhen {
    /// Called with exactly one argument (`Round(x)`; `Round(x, 0.01)` raises nothing and
    /// `Round(x, 0)` is a run-time error: BC 28.4 probe P2).
    OneArgument(&'static str),
    /// Every call.
    Always(&'static str),
    /// A filter text (argument `filter`) raises the `Make*Filter` event of the filtered field's
    /// type (argument `field`, `None`: the receiver is the field) when it holds a `%` token, or,
    /// on a date field, a word that is no standard date word ([`literal_filter_events`]).
    /// BC 28.4 probes P3 and P4 (`/work/.al-sem/engine-notes/eng691/plan.md`).
    FilterToken { filter: usize, field: Option<usize> },
    /// A view text (argument `view`, `SetView`): each `Field=FILTER(...)` of it raises as a
    /// filter text on that field does (probe P4: `WHERE(T=FILTER(%TOKEN))` raises
    /// `MakeTextFilter`).
    ViewFilter { view: usize },
}

/// A field a filter applies to, as [`platform_events_raised`] asks for its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterField<'a> {
    /// The field argument `i` of the call names.
    Arg(usize),
    /// The field a view text names (unquoted).
    Named(&'a str),
}

/// ENG-691: the builtins whose call raises a platform event, with the publishing codeunit
/// ([`UI_HELPER_TRIGGERS`], [`FILTER_HELPER_TRIGGERS`]) and when: the platform-event EDGES
/// (`EdgeKind::PlatformEvent`), apart from [`BUILTINS_RAISING_PLATFORM_EVENTS`] (the write
/// transaction's class). The report layout members stay out until a probe decides them
/// (ENG-705).
pub const PLATFORM_EVENT_EDGES: &[(&str, i64, RaiseWhen)] = &[
    (
        "System::round",
        UI_HELPER_TRIGGERS,
        RaiseWhen::OneArgument("getdefaultroundingprecision"),
    ),
    (
        "System::captionclasstranslate",
        UI_HELPER_TRIGGERS,
        RaiseWhen::Always("captionclasstranslate"),
    ),
    (
        "Record::setfilter",
        FILTER_HELPER_TRIGGERS,
        RaiseWhen::FilterToken {
            filter: 1,
            field: Some(0),
        },
    ),
    (
        "FieldRef::setfilter",
        FILTER_HELPER_TRIGGERS,
        RaiseWhen::FilterToken {
            filter: 0,
            field: None,
        },
    ),
    // Probe P4: `Query.SetFilter(Column, '%TOKEN')` raises `MakeTextFilter` (a Text column). The
    // column's type is not looked up: every `Make*Filter`, `MayRaise`.
    (
        "QueryInstance::setfilter",
        FILTER_HELPER_TRIGGERS,
        RaiseWhen::FilterToken {
            filter: 1,
            field: Some(0),
        },
    ),
    (
        "Record::setview",
        FILTER_HELPER_TRIGGERS,
        RaiseWhen::ViewFilter { view: 0 },
    ),
    (
        "RecordRef::setview",
        FILTER_HELPER_TRIGGERS,
        RaiseWhen::ViewFilter { view: 0 },
    ),
];

/// The `Make*Filter` events of [`FILTER_HELPER_TRIGGERS`], folded.
const FILTER_EVENTS: &[&str] = &[
    "makecodefilter",
    "makedatefilter",
    "makedatetimefilter",
    "makeintfilter",
    "maketextfilter",
    "maketimefilter",
];

/// Whether folded `event` is an event [`PLATFORM_EVENT_EDGES`] can raise (the build's
/// subscription scan reads it before resolving a publisher).
#[must_use]
pub fn is_platform_edge_event(event: &str) -> bool {
    FILTER_EVENTS.contains(&event)
        || PLATFORM_EVENT_EDGES.iter().any(|(_, _, w)| {
            matches!(w, RaiseWhen::OneArgument(e) | RaiseWhen::Always(e) if *e == event)
        })
}

/// A filter argument as the call site shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterText<'a> {
    /// A text literal, as written (quotes included).
    Literal(&'a str),
    /// Anything else (a variable, a label, an expression): its value is not seen.
    Unseen,
}

/// The value of AL text literal `text` (`'a''b'` -> `a'b`; a leading `@` dropped); any other
/// text as it is.
fn unquote_literal(text: &str) -> String {
    let t = text.trim();
    let t = t.strip_prefix('@').unwrap_or(t);
    match t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Some(inner) => inner.replace("''", "'"),
        None => t.to_string(),
    }
}

/// The `%` token of filter VALUE `value` (a literal's value, [`unquote_literal`]): `None` for
/// none; `Some(false)` when some token stands outside quotes; `Some(true)` when every token sits
/// inside a quoted part of the filter (`'%T'` as a filter value): BC most likely reads quoted
/// text as a literal, unprobed, so such a token only MAY raise (review r2).
fn filter_token(value: &str) -> Option<bool> {
    let chars: Vec<char> = value.chars().collect();
    let mut quoted = false;
    let mut found: Option<bool> = None;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\'' {
            quoted = !quoted;
            continue;
        }
        if c == '%'
            && chars.get(i + 1).is_some_and(|n| n.is_alphabetic())
            && (i == 0 || !chars[i - 1].is_alphanumeric())
        {
            if !quoted {
                return Some(false);
            }
            found = Some(true);
        }
    }
    found
}

/// The words a date filter takes without asking an event (probe P4: `t` and `w` raise nothing,
/// `YESTERDAY` raises `MakeDateFilter`). Only `t` and `w` were probed; the rest are the standard
/// date words and date-formula units (`today`, `workdate`, `c` for a closing date, `d`, `wd`,
/// `m`, `q`, `y`). A word not here MAY raise the event: the safe side.
const DATE_FILTER_WORDS: &[&str] = &["t", "today", "w", "workdate", "c", "d", "wd", "m", "q", "y"];

/// Whether literal filter text `text` holds a letter word that is no [`DATE_FILTER_WORDS`] entry
/// (a date field's filter may then raise `MakeDateFilter`).
fn has_unknown_date_word(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .any(|w| !DATE_FILTER_WORDS.contains(&w.to_lowercase().as_str()))
}

/// The events a LITERAL filter text `text` on a field of type `ty` (`None`: not known) raises
/// (BC 28.4 probes P3, P4): a `%` token raises the type's `Make*Filter` (unconditional; every
/// one, `MayRaise`, when the type is not known; none for a type no event serves, `Decimal`,
/// `Option`); with no token, a date field's (or an unknown field's) unknown word MAY raise
/// `MakeDateFilter`. Empty: nothing.
/// `text` is the filter's VALUE (unquoted, [`unquote_literal`]). Review r2: a token only inside
/// a quoted part, and a type whose event was not probed (`BigInteger`), only MAY raise.
fn literal_filter_events(text: &str, ty: Option<&str>) -> Vec<(&'static str, bool)> {
    if let Some(quoted) = filter_token(text) {
        return match ty {
            Some(t) => filter_event_of_type(t)
                .map(|e| vec![(e, quoted || !type_event_probed(t))])
                .unwrap_or_default(),
            None => FILTER_EVENTS.iter().map(|e| (*e, true)).collect(),
        };
    }
    let date = match ty {
        Some(t) => filter_event_of_type(t) == Some("makedatefilter"),
        None => true,
    };
    if date && has_unknown_date_word(text) {
        vec![("makedatefilter", true)]
    } else {
        Vec::new()
    }
}

/// The `Field=FILTER(...)` pairs of a view text (`SORTING(..) WHERE(A=FILTER(x),B=CONST(y))`):
/// each field name (trimmed, outer quotes removed) and the filter text inside the parentheses.
fn view_filters(text: &str) -> Vec<(&str, &str)> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    // Each `FILTER` word with an `=` before it and a `(` after it, spaces allowed around both
    // (review r2: `T = FILTER (%T)`).
    while let Some(at) = lower[from..].find("filter") {
        let word = from + at;
        let after = word + "filter".len();
        from = after;
        let Some(eq) = text[..word].trim_end().strip_suffix('=').map(str::len) else {
            continue;
        };
        let rest = &text[after..];
        let Some(open) = rest
            .trim_start()
            .starts_with('(')
            .then(|| after + (rest.len() - rest.trim_start().len()) + 1)
        else {
            continue;
        };
        let start = text[..eq].rfind(['(', ',']).map_or(0, |i| i + 1);
        let close = text[open..].find(')').map_or(text.len(), |i| open + i);
        let field = text[start..eq].trim().trim_matches('"');
        out.push((field, &text[open..close]));
        from = close.max(after);
    }
    out
}

/// The `Make*Filter` event of a field of type `type_text` (folded prefix: `Text[30]`, `Code[20]`,
/// `Date`, ...); `None` for a type no filter event serves (`Decimal`, `Option`, ...). Probed on
/// BC 28.4: text, code, date (P3); integer, `DateTime`, `Time` raise their own, `Decimal` and
/// `Option` none (P4). `BigInteger` follows the publishers' names (`MakeIntFilter`), not probed.
fn filter_event_of_type(type_text: &str) -> Option<&'static str> {
    let t = type_text.trim().to_ascii_lowercase();
    let is = |p: &str| {
        t.strip_prefix(p)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['[', ' ']))
    };
    Some(if is("text") {
        "maketextfilter"
    } else if is("code") {
        "makecodefilter"
    } else if is("datetime") {
        "makedatetimefilter"
    } else if is("date") {
        "makedatefilter"
    } else if is("time") {
        "maketimefilter"
    } else if is("integer") || is("biginteger") {
        "makeintfilter"
    } else {
        return None;
    })
}

/// Whether BC 28.4 probed the event of a field of type `type_text` (P3, P4): every type
/// [`filter_event_of_type`] maps but `BigInteger` (its `MakeIntFilter` follows the publisher's
/// name only), whose event then only MAY be raised.
fn type_event_probed(type_text: &str) -> bool {
    !type_text
        .trim()
        .to_ascii_lowercase()
        .starts_with("biginteger")
}

/// The events a filter text the site does not show, on a field of type `ty`, MAY raise: the
/// type's `Make*Filter` (none for a type no event serves), every one when the type is not known.
fn unseen_filter_events(ty: Option<&str>) -> Vec<(&'static str, bool)> {
    match ty {
        Some(t) => filter_event_of_type(t)
            .map(|e| vec![(e, true)])
            .unwrap_or_default(),
        None => FILTER_EVENTS.iter().map(|e| (*e, true)).collect(),
    }
}

/// ENG-691: the platform events a call of builtin `b` with `arity` arguments raises: the
/// publishing codeunit ([`PLATFORM_EVENT_EDGES`]) and each event (folded) with whether it only
/// MAY be raised (a filter text the site does not show, a field type it does not know: then
/// every `Make*Filter`, of which one runs, or a date word). `filter(i)` is argument `i` as a
/// filter ([`FilterText`]; `None`: no such argument), `field_type(f)` the type text of field
/// `f` ([`FilterField`]; `None`: unknown). `None`: the call raises nothing.
pub fn platform_events_raised<'t>(
    b: &BuiltinId,
    arity: usize,
    filter: impl Fn(usize) -> Option<FilterText<'t>>,
    field_type: impl Fn(FilterField<'_>) -> Option<String>,
) -> Option<(i64, Vec<(&'static str, bool)>)> {
    let id = qualified_builtin_id(b);
    let (_, codeunit, when) = PLATFORM_EVENT_EDGES.iter().find(|(x, _, _)| *x == id)?;
    let mut events = match *when {
        RaiseWhen::OneArgument(e) => (arity == 1).then(|| vec![(e, false)])?,
        RaiseWhen::Always(e) => vec![(e, false)],
        RaiseWhen::FilterToken {
            filter: fi,
            field: fa,
        } => {
            let ty = fa.and_then(|i| field_type(FilterField::Arg(i)));
            match filter(fi)? {
                FilterText::Literal(text) => {
                    literal_filter_events(&unquote_literal(text), ty.as_deref())
                }
                FilterText::Unseen => unseen_filter_events(ty.as_deref()),
            }
        }
        // The view literal's value: a `FILTER('%T')` then keeps its own quotes.
        RaiseWhen::ViewFilter { view } => match filter(view)? {
            FilterText::Literal(text) => view_filters(&unquote_literal(text))
                .into_iter()
                .flat_map(|(field, inner)| {
                    let ty = field_type(FilterField::Named(field));
                    literal_filter_events(inner, ty.as_deref())
                })
                .collect(),
            FilterText::Unseen => unseen_filter_events(None),
        },
    };
    // One entry per event; an unconditional reading wins (`false` sorts first).
    events.sort();
    events.dedup_by(|a, b| a.0 == b.0);
    (!events.is_empty()).then_some((*codeunit, events))
}

/// The class of member `m` of the catalog kind named `kind` (the `BuiltinId`
/// prefix, [`member_builtin_id`]). `None`: a member this table does not class.
fn kind_write_txn_class(kind: &str, m: &str) -> Option<WriteTxnClass> {
    use WriteTxnClass::{ModelledWrite, NoAlCodeNoDatabase as NoDb, Record, Unmodelled};
    let is = |id: &&str| id.split_once("::") == Some((kind, m));
    if BUILTINS_RAISING_PLATFORM_EVENTS
        .iter()
        .any(|(id, _)| is(id))
        || TEST_HANDLERS.iter().any(|(_, ids)| ids.iter().any(is))
    {
        return Some(Unmodelled);
    }
    Some(match kind {
        // Value types, pure and in-memory surfaces: no table at all.
        "JsonObject" | "JsonToken" | "JsonArray" | "JsonValue" | "TextBuilder" | "Text"
        | "BigText" | "SecretText" | "List" | "Dictionary" | "Xml" | "Date" | "DateTime"
        | "Time" | "Duration" | "Guid" | "Scalar" | "Version" | "ErrorInfo" | "RecordId"
        | "ModuleInfo" | "Enum" | "EnumTypeStatic" | "ProductName" | "SessionInformation"
        | "Variant" | "InStream" | "OutStream" | "FileUpload" | "Dialog" => NoDb,
        // `RunModal`: [`BUILTINS_RAISING_PLATFORM_EVENTS`].
        "FilterPageBuilder" => match m {
            "addfield" | "addfieldno" | "addrecord" | "addrecordref" | "addtable" | "count"
            | "getview" | "name" | "pagecaption" | "setview" => NoDb,
            _ => return None,
        },
        // The network and the server's file system: no database table.
        "HttpClient"
        | "HttpRequestMessage"
        | "HttpResponseMessage"
        | "HttpContent"
        | "HttpHeaders"
        | "File" => NoDb,
        // Reads (`CompanyProperty` reads the Company table).
        "CompanyProperty" => NoDb,
        "QueryInstance" => match m {
            // Runs the query's `OnBeforeOpen` trigger (AL code).
            "open" | "saveascsv" | "saveasjson" | "saveasxml" => Unmodelled,
            "close" | "columncaption" | "columnname" | "columnno" | "getfilter" | "getfilters"
            | "read" | "securityfiltering" | "setfilter" | "setrange" | "topnumberofrows" => NoDb,
            _ => return None,
        },
        // ENG-479's classification.
        "Record" | "RecordRef" => {
            crate::record_ops::record_builtin_access(m)?;
            Record
        }
        "FieldRef" => match m {
            "calcfield" | "calcsum" => Record,
            // Runs the field's `OnValidate`, a field the engine does not know.
            "validate" => Unmodelled,
            // `SetFilter`: [`BUILTINS_RAISING_PLATFORM_EVENTS`].
            "active"
            | "caption"
            | "class"
            | "enumvaluecount"
            | "fielderror"
            | "getenumvaluecaption"
            | "getenumvaluecaptionfromordinalvalue"
            | "getenumvaluename"
            | "getenumvaluenamefromordinalvalue"
            | "getenumvalueordinal"
            | "getfilter"
            | "getrangemax"
            | "getrangemin"
            | "isenum"
            | "isoptimizedfortextsearch"
            | "length"
            | "name"
            | "number"
            | "optioncaption"
            | "optionmembers"
            | "optionstring"
            | "record"
            | "relation"
            | "setrange"
            | "testfield"
            | "type"
            | "value" => NoDb,
            _ => return None,
        },
        "KeyRef" => NoDb,
        "Blob" => match m {
            "createinstream" | "createoutstream" | "hasvalue" | "length" => NoDb,
            "export" | "import" => Unmodelled,
            _ => return None,
        },
        "Media" => match m {
            "importstream" | "importfile" => ModelledWrite,
            // `MediaSet.Insert` / `Remove`: the Tenant Media Set table.
            "insert" | "remove" => Unmodelled,
            "count" | "exportfile" | "exportstream" | "findorphans" | "hasvalue" | "item"
            | "mediaid" => NoDb,
            _ => return None,
        },
        "IsolatedStorage" => match m {
            "set" | "setencrypted" | "delete" => ModelledWrite,
            "contains" | "get" => NoDb,
            _ => return None,
        },
        "Notification" => match m {
            "send" | "recall" => Unmodelled,
            "addaction" | "getdata" | "hasdata" | "id" | "message" | "scope" | "setdata" => NoDb,
            _ => return None,
        },
        "Session" => match m {
            "startsession" | "stopsession" | "setdocumentservicetoken" => Unmodelled,
            "applicationarea"
            | "applicationidentifier"
            | "bindsubscription"
            | "currentclienttype"
            | "currentexecutionmode"
            | "defaultclienttype"
            | "enableverbosetelemetry"
            | "getcurrentmoduleexecutioncontext"
            | "getexecutioncontext"
            | "getmoduleexecutioncontext"
            | "issessionactive"
            | "logauditmessage"
            | "logmessage"
            | "logsecurityaudit"
            | "sendtracetag"
            | "unbindsubscription" => NoDb,
            _ => return None,
        },
        "SessionSettings" => match m {
            "requestsessionupdate" => Unmodelled,
            "company" | "init" | "languageid" | "localeid" | "profileappid" | "profileid"
            | "profilesystemscope" | "timezone" => NoDb,
            _ => return None,
        },
        "NavApp" => match m {
            "deletearchivedata" | "restorearchivedata" | "loadpackagedata" => Unmodelled,
            "getarchiverecordref"
            | "getarchiveversion"
            | "getcallercallstackmoduleinfos"
            | "getcallermoduleinfo"
            | "getcurrentmoduleinfo"
            | "getmoduleinfo"
            | "getresource"
            | "getresourceasjson"
            | "getresourceastext"
            | "isentitled"
            | "isinstalling"
            | "isunlicensed"
            | "listresources" => NoDb,
            _ => return None,
        },
        "Database" => match m {
            "commit" => ModelledWrite,
            "alterkey"
            | "changeuserpassword"
            | "checklicensefile"
            | "copycompany"
            | "currenttransactiontype"
            | "exportdata"
            | "importdata"
            | "registertableconnection"
            | "setdefaulttableconnection"
            | "setuserpassword"
            | "unregistertableconnection" => Unmodelled,
            "companyname"
            | "datafileinformation"
            | "getdefaulttableconnection"
            | "hastableconnection"
            | "isinwritetransaction"
            | "lastusedrowversion"
            | "locktimeout"
            | "locktimeoutduration"
            | "minimumactiverowversion"
            | "sid"
            | "selectlatestversion"
            | "serialnumber"
            | "serviceinstanceid"
            | "sessionid"
            | "tenantid"
            | "userid"
            | "usersecurityid" => NoDb,
            _ => return None,
        },
        "TaskScheduler" => match m {
            "cancreatetask" | "taskexists" => NoDb,
            "canceltask" | "createtask" | "settaskready" => Unmodelled,
            _ => return None,
        },
        "NumberSequence" => match m {
            "current" | "exists" => NoDb,
            "delete" | "insert" | "next" | "range" | "restart" => Unmodelled,
            _ => return None,
        },
        "System" => match m {
            "codecoverageinclude"
            | "codecoverageload"
            | "codecoveragelog"
            | "codecoveragerefresh"
            | "createencryptionkey"
            | "deleteencryptionkey"
            | "exportencryptionkey"
            | "importencryptionkey"
            | "exportobjects"
            | "importobjects"
            | "importstreamwithurlaccess" => Unmodelled,
            // `CaptionClassTranslate`, `Round`: [`BUILTINS_RAISING_PLATFORM_EVENTS`].
            // ENG-691: `GlobalLanguage` (read or set: an in-memory session setting) and
            // `WindowsLanguage` raise no event (BC 28.4 probe).
            "globallanguage" | "windowslanguage" => NoDb,
            "abs"
            | "applicationpath"
            | "arraylen"
            | "calcdate"
            | "canloadtype"
            | "clear"
            | "clearall"
            | "clearcollectederrors"
            | "clearlasterror"
            | "closingdate"
            | "compressarray"
            | "copyarray"
            | "copystream"
            | "createdatetime"
            | "createguid"
            | "currentdatetime"
            | "dmy2date"
            | "dt2date"
            | "dt2time"
            | "dwy2date"
            | "dati2variant"
            | "date2dmy"
            | "date2dwy"
            | "decrypt"
            | "encrypt"
            | "encryptionenabled"
            | "encryptionkeyexists"
            | "evaluate"
            | "format"
            | "getcollectederrors"
            | "getdocumenturl"
            | "getdotnettype"
            | "getlasterrorcallstack"
            | "getlasterrorcode"
            | "getlasterrorobject"
            | "getlasterrortext"
            | "geturl"
            | "guiallowed"
            | "hascollectederrors"
            | "hyperlink"
            | "iscollectingerrors"
            | "isnull"
            | "isnullguid"
            | "isservicetier"
            | "normaldate"
            | "power"
            | "random"
            | "randomize"
            | "rounddatetime"
            | "sleep"
            | "temporarypath"
            | "time"
            | "today"
            | "variant2date"
            | "variant2time"
            | "workdate" => NoDb,
            _ => return None,
        },
        // Runs the object's code or its triggers (`Close`: `OnQueryClosePage` /
        // `OnClosePage`; `Activate`: may run `OnAfterGetCurrRecord`), or saves
        // the page's record.
        "PageInstance" => match m {
            "run"
            | "runmodal"
            | "saverecord"
            | "update"
            | "activate"
            | "close"
            | "enqueuebackgroundtask"
            | "cancelbackgroundtask"
            // Hands a result to the page's `OnPageBackgroundTaskCompleted`.
            | "setbackgroundtaskresult" => Unmodelled,
            "caption"
            | "editable"
            | "getbackgroundparameters"
            | "getrecord"
            | "lookupmode"
            | "objectid"
            | "promptmode"
            | "setrecord"
            | "setselectionfilter"
            | "settableview" => NoDb,
            _ => return None,
        },
        "RequestPage" => match m {
            "saverecord" | "update" | "activate" | "close" => Unmodelled,
            "caption" | "editable" | "lookupmode" | "objectid" | "setselectionfilter" => NoDb,
            _ => return None,
        },
        "ReportInstance" => match m {
            "execute" | "print" | "run" | "runmodal" | "runrequestpage" | "saveas"
            | "saveasexcel" | "saveashtml" | "saveaspdf" | "saveasword" | "saveasxml" => Unmodelled,
            // The layout members: [`BUILTINS_RAISING_PLATFORM_EVENTS`].
            "break" | "createtotals" | "formatregion" | "isreadonly" | "language" | "newpage"
            | "newpageperrecord" | "objectid" | "pageno" | "papersource" | "preview"
            | "printonlyifdetail" | "quit" | "settableview" | "showoutput" | "skip"
            | "targetformat" | "totalscausedby" | "userequestpage" => NoDb,
            _ => return None,
        },
        "XmlPortInstance" => match m {
            "export" | "import" | "importfile" | "run" => Unmodelled,
            "break" | "breakunbound" | "currentpath" | "fielddelimiter" | "fieldseparator"
            | "filename" | "quit" | "recordseparator" | "setdestination" | "setsource"
            | "settableview" | "skip" | "tableseparator" | "textencoding" => NoDb,
            _ => return None,
        },
        // A bulk table update (sol review11; d60 reads it as `Modify`'s kin).
        "DataTransfer" => Unmodelled,
        // A control add-in's JavaScript, a .NET type: not read.
        "ControlAddIn" | "DotNet" => Unmodelled,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// T0.3: entry-dispatching builtin catalog members (diagnostic-only)
// ---------------------------------------------------------------------------

/// [`BuiltinId`] text (`"{Prefix}::{method_lc}"`, see [`member_builtin_id`]) of
/// every catalog member that DISPATCHES INTO USER CODE when its target object
/// is statically known, rather than being an ordinary platform intrinsic.
///
/// `Run`/`RunModal` on the Page/Report instance catalogs (`PAGE_INSTANCE`
/// above, `member_catalog.rs:307`; `REPORT_INSTANCE`, `:316`) open the named
/// page/report — a real entry-trigger dispatch into caller-named user code,
/// not a leaf platform call. T0.3 found TWO classifier gaps that landed this
/// shape as an ordinary `Evidence::Catalog` `Builtin` route instead of an
/// entry-trigger `Run` edge into the target object; T1.3 (deep-review-
/// remediation plan) closed BOTH:
/// - `extract::classify_call`'s `ObjectRun` check
///   (`src/program/resolve/extract.rs`) now also accepts `RunModal` (not just
///   `Run`) for a Page/Report KEYWORD receiver (`Page`/`Report` used as a
///   pseudo-namespace) — classifying it as `CalleeShape::ObjectRun` instead of
///   falling through to `Member`.
/// - `resolver::resolve_member_with_args`'s `Object{kind, name_lc}` arm now
///   dispatches a declared Page/Report-typed VARIABLE receiver's
///   `Run`/`RunModal` call (`MyPage.RunModal()`) to the entry trigger too,
///   via the same `resolver::dispatch_entry_trigger` machinery
///   `resolve_object_run`'s keyword-receiver form uses — not just
///   `Codeunit.Run`.
///
/// Because of this fix, `is_entry_dispatch_builtin` should now be
/// UNREACHABLE for `Run`/`RunModal` sites in practice — every such call
/// classifies as `ObjectRun` or hits the entry-trigger special case before
/// ever reaching the instance-builtin catalog fallback that produces a
/// `Builtin` route. The const and audit stay in place as a live regression
/// backstop (see the T0.3/T1.3 CDO ratchet,
/// `cdo_builtin_dispatch_audit_flagged_count_is_pinned`, pinned at 0) — a
/// future classifier change that reopens either gap would re-populate
/// `audit.flagged` and fail that pin.
///
/// This const is consulted ONLY by the T0.3 builtin-dispatch audit
/// (`program::resolve::full`'s `builtin_dispatch_finding`) — NEVER by
/// resolution/classification itself. Diagnostic-only, does not change any
/// route/edge/histogram.
///
/// # Inclusion / exclusion (scouted against every catalog in this file)
///
/// - **Included:** `PageInstance::run`, `PageInstance::runmodal`,
///   `ReportInstance::run`, `ReportInstance::runmodal` — MS Learn documents
///   both as opening the page/report named by the call
///   (`page-run-method`/`page-runmodal-method`,
///   `report-run-method`/`report-runmodal-method`): a genuine entry dispatch
///   into the target object's own trigger chain (`OnOpenPage`/`OnInit` for
///   Page, `OnInitReport`/`OnPreReport` for Report).
/// - **Codeunit excluded:** `Codeunit.Run`/a declared Codeunit-typed
///   variable's `.Run()` can NEVER land in `builtin` — the keyword-receiver
///   form is caught by `extract::classify_call`'s `ObjectRun` check (method
///   `"run"` already matches there), and the variable-receiver form is caught
///   by `resolve_member_with_args`'s OWN `ObjectKind::Codeunit && method_lc ==
///   "run"` special case (`resolver.rs:2433`), which dispatches to the
///   `OnRun` entry trigger directly. `Codeunit` has no `RunModal` member at
///   all (MS Learn: only Page/Report document a `RunModal` overload) and
///   `object_instance_framework_kind` (`resolver.rs:2137`) returns `None` for
///   `Codeunit` — there is no instance-builtin catalog for it to fall into.
/// - **XmlPort/Query excluded from THIS list, for a reason about dispatch —
///   not about member existence.** Neither has a `Run`/`RunModal`-shaped member
///   that dispatches into user code per MS Learn: `XmlPort.Import`/`Export`
///   stream data through a declared XmlPort's OWN ports (not a fan-out into a
///   NAMED target), and `Query.Open`/`Read`/`Close` execute a platform query,
///   never a callee's code. So neither belongs in this ENTRY-DISPATCH list.
///
///   **That is NOT a reason to give them no catalog, and treating it as one was
///   a real defect** (2026-09-13): `object_instance_framework_kind` returned
///   `None` for `ObjectKind::Query`, so `V: Query "X"; V.Open()` had no catalog
///   to resolve against and became `Unknown(MemberNotFound)` — a few sites on
///   CDO, the entire residual of the north-star metric. `QUERY_INSTANCE` above
///   now supplies the members; they stay out of THIS list, which is correct.
///   This is the same conflation the Page/Report catalog fixed once already —
///   see `is_metadata_sensitive_instance_method`'s history note.
///   `XmlPort` got its catalog (`XMLPORT_INSTANCE`) on 2026-10-07 (S9.0e), when
///   CDO's dependency bodies gave it a population of `currXMLport.*` sites.
pub const ENTRY_DISPATCH_BUILTIN_IDS: &[&str] = &[
    "PageInstance::run",
    "PageInstance::runmodal",
    "ReportInstance::run",
    "ReportInstance::runmodal",
];

/// The catalog builtins that run USER code although they resolve as a
/// `Catalog` route (#63, spec `2026-10-13-callgraph-export-design.md` §4.5 and
/// fact 8): each runs an object or fires record triggers the edge does not name.
/// The call-graph export turns such a route into a bounded hub edge. Wider than
/// [`ENTRY_DISPATCH_BUILTIN_IDS`], which lists only the entry-dispatching ones
/// the T0.3 audit justifies.
pub const DISPATCHING_BUILTINS: &[(&str, DispatchingBuiltin)] = &[
    (
        "PageInstance::run",
        DispatchingBuiltin::Run(ObjectKind::Page),
    ),
    (
        "PageInstance::runmodal",
        DispatchingBuiltin::Run(ObjectKind::Page),
    ),
    (
        "PageInstance::enqueuebackgroundtask",
        DispatchingBuiltin::Run(ObjectKind::Codeunit),
    ),
    (
        "ReportInstance::run",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::runmodal",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::execute",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::print",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::runrequestpage",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::saveas",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::saveasexcel",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::saveashtml",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::saveaspdf",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::saveasword",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "ReportInstance::saveasxml",
        DispatchingBuiltin::Run(ObjectKind::Report),
    ),
    (
        "XmlPortInstance::run",
        DispatchingBuiltin::Run(ObjectKind::XmlPort),
    ),
    (
        "XmlPortInstance::import",
        DispatchingBuiltin::Run(ObjectKind::XmlPort),
    ),
    (
        "XmlPortInstance::export",
        DispatchingBuiltin::Run(ObjectKind::XmlPort),
    ),
    (
        "QueryInstance::open",
        DispatchingBuiltin::Run(ObjectKind::Query),
    ),
    (
        "QueryInstance::saveascsv",
        DispatchingBuiltin::Run(ObjectKind::Query),
    ),
    (
        "QueryInstance::saveasjson",
        DispatchingBuiltin::Run(ObjectKind::Query),
    ),
    (
        "QueryInstance::saveasxml",
        DispatchingBuiltin::Run(ObjectKind::Query),
    ),
    (
        "Session::startsession",
        DispatchingBuiltin::Run(ObjectKind::Codeunit),
    ),
    (
        "TaskScheduler::createtask",
        DispatchingBuiltin::Run(ObjectKind::Codeunit),
    ),
    ("RecordRef::insert", DispatchingBuiltin::Record("insert")),
    ("RecordRef::modify", DispatchingBuiltin::Record("modify")),
    ("RecordRef::delete", DispatchingBuiltin::Record("delete")),
    ("RecordRef::deleteall", DispatchingBuiltin::Record("delete")),
    ("RecordRef::rename", DispatchingBuiltin::Record("rename")),
    ("FieldRef::validate", DispatchingBuiltin::Record("validate")),
    // A record-typed receiver the extractor did not classify as a record
    // operation (a compound receiver) reaches the `Record` catalog.
    ("Record::insert", DispatchingBuiltin::Record("insert")),
    ("Record::modify", DispatchingBuiltin::Record("modify")),
    ("Record::modifyall", DispatchingBuiltin::Record("modify")),
    ("Record::delete", DispatchingBuiltin::Record("delete")),
    ("Record::deleteall", DispatchingBuiltin::Record("delete")),
    ("Record::rename", DispatchingBuiltin::Record("rename")),
    ("Record::validate", DispatchingBuiltin::Record("validate")),
];

/// What a [`DISPATCHING_BUILTINS`] entry runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchingBuiltin {
    /// An object of this kind (its triggers).
    Run(ObjectKind),
    /// The record triggers of this operation family.
    Record(&'static str),
}

/// The [`DISPATCHING_BUILTINS`] entry for `id`, if any.
#[must_use]
pub fn dispatching_builtin(id: &BuiltinId) -> Option<DispatchingBuiltin> {
    DISPATCHING_BUILTINS
        .iter()
        .find(|(k, _)| *k == id.0)
        .map(|(_, d)| *d)
}

/// #155: `true` when `id` is the transaction commit — the global `Commit`
/// (`commit`, [`crate::program::resolve::builtins`]) or the same method called
/// on its declaring type, `Database.Commit` (`Database::commit`). The body
/// walk's side of the same rule is `program::body::ir_walk`'s
/// `is_commit_callee`; the key join pairs the two.
#[must_use]
pub fn is_commit_builtin(id: &BuiltinId) -> bool {
    matches!(id.0.as_str(), "commit" | "Database::commit")
}

/// `true` when `id`'s text is one of [`ENTRY_DISPATCH_BUILTIN_IDS`] — a
/// `Builtin` route the T0.3 audit must justify (flag or mark indeterminate)
/// rather than silently accept. Diagnostic-only (see the const's doc).
#[must_use]
pub fn is_entry_dispatch_builtin(id: &BuiltinId) -> bool {
    ENTRY_DISPATCH_BUILTIN_IDS.contains(&id.0.as_str())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// ENG-492: `resolver::resolve_bare_with_args` binds a bare Record method in a table or a
    /// page to the implicit Rec before the global catalog (Step 4) and the page's own methods
    /// (Step 4a). That moves no other binding only while no Record method is also on a
    /// bare-callable kind or on `PageInstance`, and while no Record method is a name the
    /// resolver holds proven to have no bare form (`INSTANCE_ONLY_NEVER_BARE`,
    /// `NO_BARE_GLOBAL_FORM`), which Step 3 would otherwise bind before Step 4 skips it.
    #[test]
    fn no_record_method_is_bare_callable_elsewhere() {
        use crate::program::resolve::resolver::{INSTANCE_ONLY_NEVER_BARE, NO_BARE_GLOBAL_FORM};
        for m in RECORD.iter() {
            for set in [
                &SYSTEM,
                &DIALOG,
                &DATABASE,
                &TEXT,
                &SESSION,
                &PAGE_INSTANCE,
                &INSTANCE_ONLY_NEVER_BARE,
                &NO_BARE_GLOBAL_FORM,
            ] {
                assert!(!set.contains(m), "{m}");
            }
        }
    }

    /// `QUERY_INSTANCE` membership, per MS Learn's Query data type reference.
    /// The wiring that routes a `Query` object here is pinned separately in
    /// `resolver.rs` — a correct set nothing routes to is the failure mode that
    /// actually occurred.
    #[test]
    fn query_instance_members_resolve() {
        let kind = FrameworkKind::QueryInstance;
        // The three CDO actually calls.
        for m in ["open", "read", "close"] {
            assert!(member_builtin(MemberCatalogKind::Framework(&kind), m));
        }
        // A representative spread of the rest of the documented surface.
        for m in [
            "setrange",
            "setfilter",
            "topnumberofrows",
            "getfilters",
            "saveasxml",
        ] {
            assert!(member_builtin(MemberCatalogKind::Framework(&kind), m));
        }
        // Not a Query member: `Find` is Record vocabulary, and catalogs must not
        // accept a method merely because some other AL type has it.
        assert!(!member_builtin(MemberCatalogKind::Framework(&kind), "find"));
        assert!(!member_builtin(
            MemberCatalogKind::Framework(&kind),
            "notamethod"
        ));
    }

    #[test]
    fn json_object_members_resolve() {
        let kind = FrameworkKind::JsonObject;
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "add"));
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "get"));
        assert!(member_builtin(
            MemberCatalogKind::Framework(&kind),
            "contains"
        ));
        assert!(!member_builtin(
            MemberCatalogKind::Framework(&kind),
            "notamethod"
        ));
    }

    #[test]
    fn fieldref_members_resolve() {
        assert!(member_builtin(MemberCatalogKind::FieldRef, "value"));
        assert!(member_builtin(MemberCatalogKind::FieldRef, "validate"));
        assert!(member_builtin(MemberCatalogKind::FieldRef, "name"));
        assert!(!member_builtin(MemberCatalogKind::FieldRef, "notamethod"));
    }

    #[test]
    fn httpclient_members_resolve() {
        let kind = FrameworkKind::HttpClient;
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "get"));
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "post"));
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "put"));
        assert!(!member_builtin(
            MemberCatalogKind::Framework(&kind),
            "fetch"
        ));
    }

    #[test]
    fn recordref_members_resolve() {
        assert!(member_builtin(MemberCatalogKind::RecordRef, "field"));
        assert!(member_builtin(MemberCatalogKind::RecordRef, "open"));
        assert!(member_builtin(MemberCatalogKind::RecordRef, "close"));
        assert!(!member_builtin(MemberCatalogKind::RecordRef, "notamethod"));
    }

    #[test]
    fn record_members_resolve() {
        assert!(member_builtin(MemberCatalogKind::Record, "find"));
        assert!(member_builtin(MemberCatalogKind::Record, "setrange"));
        assert!(member_builtin(MemberCatalogKind::Record, "insert"));
        assert!(!member_builtin(
            MemberCatalogKind::Record,
            "calculatediscount"
        ));
    }

    /// ENG-479 contract: every `Record` and `RecordRef` builtin has a database
    /// access class, so a builtin added to the catalog cannot slip in
    /// unclassified; and every write or lock is a record operation the body walk
    /// emits, classified a write or lock by the one class table, with a table
    /// fact, and an operation on a call's result too. (The C# translator derives
    /// its writes from the same table: `translate::record_op`.)
    /// Breaks (2026-12-07): drop `mark` from the classification -> names
    /// `Record::mark`; drop `addlink` from `record_op_type` -> `Record::addlink
    /// writes but is no record operation`. Each fails; restored, it passes.
    #[test]
    fn every_record_builtin_has_a_database_access_class() {
        use crate::engine::l5::op_classification::{OpEffectClass, classify_op};
        use crate::record_ops::{DbAccess, record_builtin_access, record_op_type};
        let mut unclassified: Vec<String> = Vec::new();
        for (kind, set) in [("Record", &RECORD), ("RecordRef", &RECORDREF)] {
            for m in set.iter() {
                let Some(access) = record_builtin_access(m) else {
                    unclassified.push(format!("{kind}::{m}"));
                    continue;
                };
                let want = match access {
                    DbAccess::Write(_) => OpEffectClass::DbWrite,
                    DbAccess::Lock => OpEffectClass::DbLock,
                    DbAccess::Read | DbAccess::None => continue,
                };
                let op = record_op_type(m)
                    .unwrap_or_else(|| panic!("{kind}::{m} writes but is no record operation"));
                assert_eq!(classify_op(op), want, "{kind}::{m} ({op})");
                // d50, the spans and the trap search read the table facts.
                assert!(
                    crate::program::body::capability::table_commit::map_op(op).is_some(),
                    "{kind}::{m} ({op}) has no table fact"
                );
                // A call's result (`GetRow().AddLink()`) is an operation too.
                assert!(
                    crate::record_ops::touches_table(m),
                    "{kind}::{m} is no operation on a call's result"
                );
            }
        }
        assert!(
            unclassified.is_empty(),
            "Record/RecordRef builtins with no database access class (record_ops::record_builtin_access): {unclassified:?}"
        );
    }

    /// ENG-488 (d11/d21 design §2.4, r1 P2-12): the record-state table is total over the catalog's
    /// `Record` and `RecordRef` members, and holds nothing else, so a new builtin must be classed there
    /// before any reader sees it. DISCRIMINATION (2026-12-07): the `"settable"` row removed fails
    /// "no row"; a row `"notamethod"` added fails "not in the catalog".
    #[test]
    fn every_record_builtin_has_a_state_row() {
        use crate::engine::record_state;
        let missing: Vec<String> = [("Record", &RECORD), ("RecordRef", &RECORDREF)]
            .into_iter()
            .flat_map(|(kind, set)| set.iter().map(move |m| (kind, *m)))
            .filter(|(_, m)| record_state::lookup(m).is_none())
            .map(|(kind, m)| format!("{kind}::{m}"))
            .collect();
        assert!(
            missing.is_empty(),
            "Record/RecordRef builtins with no row in engine::record_state: {missing:?}"
        );
        let extra: Vec<&str> = record_state::names()
            .filter(|n| !RECORD.contains(n) && !RECORDREF.contains(n))
            .collect();
        assert!(
            extra.is_empty(),
            "engine::record_state rows that are not in the catalog: {extra:?}"
        );
    }

    /// ENG-464: the Media importers are catalog members, under the id the
    /// resolver gives them.
    #[test]
    fn the_media_importers_are_catalog_members() {
        for m in ["importstream", "importfile"] {
            let id = member_builtin_id(MemberCatalogKind::Framework(&FrameworkKind::Media), m)
                .unwrap_or_else(|| panic!("Media::{m} is no catalog member"));
            assert!(builtin_imports_media(&id), "{id:?}");
        }
        let read = member_builtin_id(
            MemberCatalogKind::Framework(&FrameworkKind::Media),
            "hasvalue",
        )
        .unwrap();
        assert!(!builtin_imports_media(&read));
    }

    /// ENG-464 (sol review11): every catalog entry has an explicit write-transaction class, so
    /// "known" is never a default: a member added to the catalog with no class fails here
    /// (proved: a fake `Media` member made this red). Bare globals take the class of their
    /// bare-callable kind, or `Unmodelled`. Prints the class counts (`--nocapture`).
    #[test]
    fn builtin_write_txn_class_is_total() {
        use FrameworkKind as F;
        let kinds = [
            F::JsonObject,
            F::JsonToken,
            F::JsonArray,
            F::JsonValue,
            F::HttpClient,
            F::HttpRequestMessage,
            F::HttpResponseMessage,
            F::HttpContent,
            F::HttpHeaders,
            F::InStream,
            F::OutStream,
            F::TextBuilder,
            F::Text,
            F::BigText,
            F::SecretText,
            F::List,
            F::Dictionary,
            F::Xml,
            F::Date,
            F::DateTime,
            F::Time,
            F::Duration,
            F::Guid,
            F::Blob,
            F::Media,
            F::Notification,
            F::ErrorInfo,
            F::RecordId,
            F::ModuleInfo,
            F::DataTransfer,
            F::SessionSettings,
            F::FilterPageBuilder,
            F::File,
            F::FileUpload,
            F::NumberSequence,
            F::Version,
            F::Scalar,
            F::Dialog,
            F::PageInstance,
            F::ReportInstance,
            F::XmlPortInstance,
            F::RequestPage,
            F::QueryInstance,
            F::Session,
            F::NavApp,
            F::Database,
            F::IsolatedStorage,
            F::TaskScheduler,
            F::System,
            F::CompanyProperty,
            F::SessionInformation,
            F::ProductName,
            F::Enum,
            F::EnumTypeStatic,
        ];
        // A new `FrameworkKind` fails to compile here: add it to `kinds` above.
        for k in &kinds {
            match k {
                F::JsonObject
                | F::JsonToken
                | F::JsonArray
                | F::JsonValue
                | F::HttpClient
                | F::HttpRequestMessage
                | F::HttpResponseMessage
                | F::HttpContent
                | F::HttpHeaders
                | F::InStream
                | F::OutStream
                | F::TextBuilder
                | F::Text
                | F::BigText
                | F::SecretText
                | F::List
                | F::Dictionary
                | F::Xml
                | F::Date
                | F::DateTime
                | F::Time
                | F::Duration
                | F::Guid
                | F::Blob
                | F::Media
                | F::Notification
                | F::ErrorInfo
                | F::RecordId
                | F::ModuleInfo
                | F::DataTransfer
                | F::SessionSettings
                | F::FilterPageBuilder
                | F::File
                | F::FileUpload
                | F::NumberSequence
                | F::Version
                | F::Scalar
                | F::Dialog
                | F::PageInstance
                | F::ReportInstance
                | F::XmlPortInstance
                | F::RequestPage
                | F::QueryInstance
                | F::Session
                | F::NavApp
                | F::Database
                | F::IsolatedStorage
                | F::TaskScheduler
                | F::System
                | F::CompanyProperty
                | F::SessionInformation
                | F::ProductName
                | F::Enum
                | F::EnumTypeStatic => {}
                F::Other(_) => unreachable!(),
            }
        }
        let framework = kinds.iter().flat_map(|k| {
            framework_set(k)
                .into_iter()
                .flat_map(|s| s.iter())
                .map(move |m| member_builtin_id(MemberCatalogKind::Framework(k), m).unwrap())
        });
        let records = [
            (MemberCatalogKind::Record, &RECORD),
            (MemberCatalogKind::RecordRef, &RECORDREF),
            (MemberCatalogKind::FieldRef, &FIELDREF),
            (MemberCatalogKind::KeyRef, &KEYREF),
        ]
        .into_iter()
        .flat_map(|(k, s)| s.iter().map(move |m| member_builtin_id(k, m).unwrap()));
        let globals = crate::program::resolve::global_builtins::GLOBAL_BUILTIN_METHODS
            .iter()
            .map(|m| BuiltinId((*m).to_string()));
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        let mut missing = Vec::new();
        let members = framework.chain(records).collect::<Vec<_>>();
        // Every platform-event entry names a real catalog member (no typo hides one).
        let handled = TEST_HANDLERS
            .iter()
            .flat_map(|(h, ids)| ids.iter().map(move |id| (*id, *h)));
        for (id, event) in BUILTINS_RAISING_PLATFORM_EVENTS
            .iter()
            .copied()
            .chain(handled)
        {
            assert!(
                members.iter().any(|m| m.0 == id),
                "{id} ({event}) is no catalog member"
            );
            assert_eq!(
                builtin_write_txn_class(&BuiltinId(id.into())),
                Some(WriteTxnClass::Unmodelled),
                "{id}"
            );
        }
        for (part, ids) in [("member", members), ("global", globals.collect())] {
            for id in ids {
                // ENG-345: the same for the error a call raises.
                if crate::program::resolve::raise_class::builtin_raise_class(&id).is_none() {
                    missing.push(format!("{} (raise class)", id.0));
                }
                match builtin_write_txn_class(&id) {
                    Some(c) => *counts.entry(format!("{part} {c:?}")).or_default() += 1,
                    None => missing.push(id.0),
                }
            }
        }
        eprintln!("write-transaction classes: {counts:?}");
        assert!(
            missing.is_empty(),
            "catalog entries with no class: {missing:?}"
        );
        // The classes the pending-write rule leans on.
        let class = |s: &str| builtin_write_txn_class(&BuiltinId(s.into()));
        assert_eq!(
            class("DataTransfer::copyfields"),
            Some(WriteTxnClass::Unmodelled)
        );
        assert_eq!(class("Media::insert"), Some(WriteTxnClass::Unmodelled));
        assert_eq!(
            class("Media::importstream"),
            Some(WriteTxnClass::ModelledWrite)
        );
        assert_eq!(class("format"), Some(WriteTxnClass::NoAlCodeNoDatabase));
        // Raises `UI Helper Triggers.CaptionClassTranslate` (sol review12).
        assert_eq!(
            class("captionclasstranslate"),
            Some(WriteTxnClass::Unmodelled)
        );
        // A test handler may run AL inside these (sol review13).
        for s in [
            "confirm",
            "message",
            "strmenu",
            "hyperlink",
            "HttpClient::send",
        ] {
            assert_eq!(class(s), Some(WriteTxnClass::Unmodelled), "{s}");
        }
        assert!(crate::analysis::is_framework_invocation_attribute(
            "HttpClientHandler"
        ));
        assert_eq!(class("commit"), Some(WriteTxnClass::ModelledWrite));
        assert_eq!(class("modify"), Some(WriteTxnClass::Unmodelled));
    }

    /// ENG-691 (the orchestrator's row): `Record.SetFilter` raises a filter event, but its
    /// write-transaction class stays master's (`Record`, opening no unmodelled write
    /// transaction): its edges come from [`PLATFORM_EVENT_EDGES`], never from
    /// [`BUILTINS_RAISING_PLATFORM_EVENTS`]. `GlobalLanguage` / `WindowsLanguage` left that list
    /// (BC 28.4: they raise nothing) for their kind's class.
    ///
    /// Discrimination (2026-12-19): adding `Record::setfilter` to
    /// `BUILTINS_RAISING_PLATFORM_EVENTS` fails it (`left: Some(Unmodelled), right:
    /// Some(Record)`); restored, it passes.
    #[test]
    fn record_setfilter_write_txn_class_is_unchanged() {
        let b = BuiltinId("Record::setfilter".into());
        assert_eq!(builtin_write_txn_class(&b), Some(WriteTxnClass::Record));
        assert!(!builtin_may_open_unmodelled_write_txn(&b, &[]));
        assert!(!builtin_may_write_unmodelled_table(&b));
        for s in ["globallanguage", "windowslanguage"] {
            assert_eq!(
                builtin_write_txn_class(&BuiltinId(s.into())),
                Some(WriteTxnClass::NoAlCodeNoDatabase),
                "{s}"
            );
        }
    }

    /// ENG-691: when a builtin call raises its platform event (BC 28.4 probes P2, P3).
    ///
    /// Discrimination (2026-12-19): dropping the `arity == 1` check in `platform_events_raised`
    /// fails it (`Round(x, 0.01)`: `left: Some((2000000004, [("getdefaultroundingprecision",
    /// false)])), right: None`); restored, it passes. The token loop runs through
    /// `platform_events_raised` (the production entry), so a break in `filter_token` (the token
    /// rule it reads) reaches it: see the CLI rows' records.
    #[test]
    fn platform_events_raised_follows_the_probes() {
        let raised =
            |id: &str, arity: usize, filter: Option<FilterText<'static>>, ty: Option<&str>| {
                platform_events_raised(
                    &BuiltinId(id.into()),
                    arity,
                    |_| filter,
                    |_| ty.map(str::to_string),
                )
            };
        let round = Some((
            UI_HELPER_TRIGGERS,
            vec![("getdefaultroundingprecision", false)],
        ));
        assert_eq!(raised("round", 1, None, None), round);
        assert_eq!(raised("System::round", 1, None, None), round);
        assert_eq!(raised("round", 2, None, None), None, "Round(x, 0.01)");
        assert_eq!(
            raised("captionclasstranslate", 2, None, None),
            Some((UI_HELPER_TRIGGERS, vec![("captionclasstranslate", false)]))
        );
        let text = Some("Text[30]");
        assert_eq!(
            raised(
                "Record::setfilter",
                2,
                Some(FilterText::Literal("'abc*'")),
                text
            ),
            None,
            "no token"
        );
        assert_eq!(
            raised(
                "Record::setfilter",
                3,
                Some(FilterText::Literal("'%1'")),
                text
            ),
            None,
            "a placeholder"
        );
        assert_eq!(
            raised(
                "Record::setfilter",
                2,
                Some(FilterText::Literal("'%P691TOKEN'")),
                text
            ),
            Some((FILTER_HELPER_TRIGGERS, vec![("maketextfilter", false)]))
        );
        assert_eq!(
            raised(
                "Record::setfilter",
                2,
                Some(FilterText::Unseen),
                Some("Code[20]")
            ),
            Some((FILTER_HELPER_TRIGGERS, vec![("makecodefilter", true)])),
            "a filter the site does not show may raise"
        );
        assert_eq!(
            raised(
                "Record::setfilter",
                2,
                Some(FilterText::Literal("'%T'")),
                Some("Decimal")
            ),
            None,
            "no filter event serves the type"
        );
        let all = raised(
            "FieldRef::setfilter",
            1,
            Some(FilterText::Literal("'%T'")),
            None,
        )
        .expect("a token on a field of unknown type");
        assert_eq!(all.0, FILTER_HELPER_TRIGGERS);
        assert_eq!(all.1.len(), FILTER_EVENTS.len());
        assert!(all.1.iter().all(|(_, maybe)| *maybe));
        assert_eq!(raised("Record::setrange", 2, None, None), None);
        assert_eq!(raised("message", 1, None, None), None);
        // Probe P4: a token is `%` followed by a letter.
        for (text, token) in [
            ("'%1'", false),
            ("'%1|%2'", false),
            ("'1..5'", false),
            ("'%TODAY'", true),
            ("'%1|%X'", true),
            ("'50%'", false),
            ("'%*'", false),
            ("'a%b'", false),
            ("'x|%T'", true),
        ] {
            // Through the production entry (a `Text` field: a token raises `MakeTextFilter`).
            assert_eq!(
                raised(
                    "Record::setfilter",
                    2,
                    Some(FilterText::Literal(text)),
                    text_ty()
                )
                .is_some(),
                token,
                "{text}"
            );
        }
        for text in ["'50%'", "'%*'", "'a%b'"] {
            assert_eq!(
                raised(
                    "Record::setfilter",
                    2,
                    Some(FilterText::Literal(text)),
                    text_ty()
                ),
                None,
                "{text}: no token"
            );
        }
    }

    fn text_ty() -> Option<&'static str> {
        Some("Text[30]")
    }

    /// ENG-691: BC 28.4 probe P4's rows (plan.md, "Probe P4"): a date word, the per-type events,
    /// `Decimal` / `Option` raising nothing, `Query.SetFilter` and `SetView`.
    ///
    /// Discrimination (2026-12-19), each break alone, restored after: dropping the date-word
    /// branch of `literal_filter_events` fails the `YESTERDAY` row (`left: None`); mapping
    /// `decimal` to `makeintfilter` in `filter_event_of_type` fails the Decimal row (`Decimal`:
    /// `left: Some(.. makeintfilter ..), right: None`); reading the `ViewFilter` arm's literal as
    /// unseen fails the SetView row (every `Make*Filter`, `true`); searching `view_filters` for
    /// the exact `=filter(` again fails the spaced SetView row (`left: None`); making
    /// `type_event_probed` always true fails the BigInteger row (`makeintfilter`, `false` for
    /// `true`); having `filter_token` ignore quotes fails the first quoted-token row (`'''%T'''`:
    /// `false` for `true`; the test stops there). Restored, it passes.
    #[test]
    fn platform_events_raised_follows_probe_p4() {
        let raised = |id: &str,
                      filter: FilterText<'static>,
                      ty: &dyn Fn(FilterField<'_>) -> Option<String>| {
            platform_events_raised(&BuiltinId(id.into()), 2, |_| Some(filter), ty)
        };
        let typed = |t: &'static str| move |_: FilterField<'_>| Some(t.to_string());
        let unknown = |_: FilterField<'_>| -> Option<String> { None };
        let f = |e: &'static str, maybe: bool| Some((FILTER_HELPER_TRIGGERS, vec![(e, maybe)]));
        let lit = FilterText::Literal;
        // A date field: an unknown word MAY raise; a standard word does not; a token does.
        assert_eq!(
            raised("Record::setfilter", lit("'YESTERDAY'"), &typed("Date")),
            f("makedatefilter", true)
        );
        for w in ["'t'", "'w'", "'010124..t'"] {
            assert_eq!(
                raised("Record::setfilter", lit(w), &typed("Date")),
                None,
                "{w}"
            );
        }
        assert_eq!(
            raised("Record::setfilter", lit("'%P'"), &typed("Date")),
            f("makedatefilter", false)
        );
        // A text field's word is no date word.
        assert_eq!(
            raised("Record::setfilter", lit("'YESTERDAY'"), &typed("Text[30]")),
            None
        );
        for (ty, event) in [
            ("Integer", "makeintfilter"),
            ("DateTime", "makedatetimefilter"),
            ("Time", "maketimefilter"),
            ("Text[30]", "maketextfilter"),
            ("Code[20]", "makecodefilter"),
            ("Date", "makedatefilter"),
        ] {
            assert_eq!(
                raised("Record::setfilter", lit("'%T'"), &typed(ty)),
                f(event, false),
                "{ty}"
            );
        }
        // Review r2: `BigInteger` was not probed: its `MakeIntFilter` only MAY be raised.
        assert_eq!(
            raised("Record::setfilter", lit("'%T'"), &typed("BigInteger")),
            f("makeintfilter", true)
        );
        // Review r2: a token inside a quoted filter value (unprobed: most likely a literal)
        // only MAY raise; the same token unquoted raises.
        assert_eq!(
            raised("Record::setfilter", lit("'''%T'''"), &typed("Text[30]")),
            f("maketextfilter", true)
        );
        assert_eq!(
            raised("Record::setfilter", lit("'''x''|%T'"), &typed("Text[30]")),
            f("maketextfilter", false),
            "a token outside the quoted part"
        );
        for ty in ["Decimal", "Option"] {
            assert_eq!(
                raised("Record::setfilter", lit("'%T'"), &typed(ty)),
                None,
                "{ty}"
            );
        }
        // Query.SetFilter: the column's type is not looked up.
        let q = raised("QueryInstance::setfilter", lit("'%TOKEN'"), &unknown)
            .expect("a token on a query column");
        assert!(q.1.contains(&("maketextfilter", true)), "{q:?}");
        // SetView: the view's `FILTER(...)` of field `T`, a text field.
        let by_name = |f: FilterField<'_>| match f {
            FilterField::Named(n) if n.eq_ignore_ascii_case("T") => Some("Text[30]".to_string()),
            _ => None,
        };
        assert_eq!(
            raised(
                "Record::setview",
                lit("'WHERE(T=FILTER(%TOKEN))'"),
                &by_name
            ),
            f("maketextfilter", false)
        );
        // Review r2: spaces around `=` and before `(`.
        assert_eq!(
            raised(
                "Record::setview",
                lit("'WHERE(T = FILTER (%TOKEN))'"),
                &by_name
            ),
            f("maketextfilter", false)
        );
        assert_eq!(
            raised("Record::setview", lit("'WHERE(T=FILTER(abc*))'"), &by_name),
            None
        );
        // Review r2: `FILTER('%TOKEN')`, the token quoted inside the view: only MAY raise.
        assert_eq!(
            raised(
                "Record::setview",
                lit("'WHERE(T=FILTER(''%TOKEN''))'"),
                &by_name
            ),
            f("maketextfilter", true)
        );
        let unseen = raised("RecordRef::setview", FilterText::Unseen, &unknown)
            .expect("a view the site does not show");
        assert!(unseen.1.iter().all(|(_, maybe)| *maybe));
    }

    #[test]
    fn keyref_members_resolve() {
        assert!(member_builtin(MemberCatalogKind::KeyRef, "fieldcount"));
        assert!(member_builtin(MemberCatalogKind::KeyRef, "fieldindex"));
        assert!(!member_builtin(MemberCatalogKind::KeyRef, "notamethod"));
    }

    // `controladdin_any_method_is_builtin` (the pre-Task-1 "every ControlAddIn
    // method is unconditionally builtin" test) was REMOVED here, not flipped —
    // `FrameworkKind::ControlAddIn` no longer exists (receiver-closure plan,
    // Task 1: the addin's member surface is now gated per-instance, not a
    // single uniform catalog entry). Its closed-if-known replacement lives in
    // `resolver.rs`'s `ReceiverType::ControlAddIn` dispatch tests
    // (`resolve_member_controladdin_*`), and the TRUE unconditional-accept
    // case that survives (`ControlAddInSurface::TruePlatform`) is covered
    // there too (`resolve_member_controladdin_true_platform_any_method_is_catalog`).

    #[test]
    fn other_kind_returns_false() {
        let kind = FrameworkKind::Other("unknowntype".to_string());
        assert!(!member_builtin(
            MemberCatalogKind::Framework(&kind),
            "somemethod"
        ));
    }

    #[test]
    fn member_builtin_id_format() {
        let kind = FrameworkKind::JsonObject;
        let id = member_builtin_id(MemberCatalogKind::Framework(&kind), "add").unwrap();
        assert_eq!(id.0, "JsonObject::add");

        let id2 = member_builtin_id(MemberCatalogKind::FieldRef, "value").unwrap();
        assert_eq!(id2.0, "FieldRef::value");

        let id3 = member_builtin_id(MemberCatalogKind::RecordRef, "open").unwrap();
        assert_eq!(id3.0, "RecordRef::open");

        let id4 = member_builtin_id(MemberCatalogKind::Record, "insert").unwrap();
        assert_eq!(id4.0, "Record::insert");

        assert!(member_builtin_id(MemberCatalogKind::Framework(&kind), "notamethod").is_none());
    }

    /// beyond-1B.3b Task 1 review-fix (Finding 2): pins the catalog's ACTUAL
    /// structural guarantee — membership is an EXACT-STRING lookup in a
    /// RECEIVER-KIND-SCOPED `phf::Set` (selected by `kind`), with no hash/
    /// fingerprint digest stored or compared, so a near-miss name (not a real
    /// catalog member for that receiver kind) and a cross-kind miss (a real
    /// member of a DIFFERENT receiver kind's set) are both fail-closed
    /// REJECTED (`None`), never classified `builtin` by coincidence.
    ///
    /// (A prior revision of this test exercised a `member_builtin_id_checked`
    /// wrapper that re-derived the same query and compared its own output to
    /// itself — an unreachable guard, since `BuiltinId`'s suffix is built
    /// directly from `method_lc` and `member_builtin` already scopes
    /// membership by receiver kind before the wrapper's own check could run.
    /// The wrapper added no behavior beyond `member_builtin_id`/
    /// `member_builtin` themselves, so it was removed; THIS test now asserts
    /// the real fail-closed contract directly against the phf-backed
    /// functions that resolver.rs actually calls.)
    #[test]
    fn member_builtin_id_is_name_exact_and_rejects_near_miss() {
        let id = member_builtin_id(MemberCatalogKind::Record, "setrange").unwrap();
        assert_eq!(id.0, "Record::setrange");

        // Near-miss: not a real catalog member for this receiver kind.
        assert!(member_builtin_id(MemberCatalogKind::Record, "setrangex").is_none());
        assert!(!member_builtin(MemberCatalogKind::Record, "setrangex"));
        // Cross-kind miss: "strlen" is a Text/global method, not a Record method.
        assert!(member_builtin_id(MemberCatalogKind::Record, "strlen").is_none());
        assert!(!member_builtin(MemberCatalogKind::Record, "strlen"));
    }

    /// #63: every `DISPATCHING_BUILTINS` id is a builtin id the resolver can
    /// actually emit — a real member of the catalog its prefix names, spelled
    /// the way `member_builtin_id` spells it. A misspelt entry would never match
    /// a route, and its user-code dispatch would close silently.
    #[test]
    fn dispatching_builtins_are_real_catalog_ids() {
        for (id, _) in DISPATCHING_BUILTINS {
            let (prefix, method) = id.split_once("::").expect("Prefix::method");
            let built = match prefix {
                "RecordRef" => member_builtin_id(MemberCatalogKind::RecordRef, method),
                "FieldRef" => member_builtin_id(MemberCatalogKind::FieldRef, method),
                "Record" => member_builtin_id(MemberCatalogKind::Record, method),
                other => {
                    let kind = match other {
                        "PageInstance" => FrameworkKind::PageInstance,
                        "ReportInstance" => FrameworkKind::ReportInstance,
                        "XmlPortInstance" => FrameworkKind::XmlPortInstance,
                        "QueryInstance" => FrameworkKind::QueryInstance,
                        "Session" => FrameworkKind::Session,
                        "TaskScheduler" => FrameworkKind::TaskScheduler,
                        _ => panic!("unexpected prefix {other} in {id}"),
                    };
                    member_builtin_id(MemberCatalogKind::Framework(&kind), method)
                }
            };
            assert_eq!(
                built.map(|b| b.0),
                Some(id.to_string()),
                "{id} is not an id the catalog emits"
            );
            assert!(dispatching_builtin(&BuiltinId(id.to_string())).is_some());
        }
        // Every entry-dispatching builtin the T0.3 audit tracks is dispatching.
        for id in ENTRY_DISPATCH_BUILTIN_IDS {
            assert!(
                dispatching_builtin(&BuiltinId(id.to_string())).is_some(),
                "{id}"
            );
        }
        assert!(dispatching_builtin(&BuiltinId("Record::setrange".into())).is_none());
    }

    /// TLS-51: every builtin that runs a `Page`/`Report`/`XmlPort`/`Query`
    /// starts that object in the resolver (`dataset::starts_object`), so a call
    /// on a typed receiver is a `run` route. `alsem graph` no longer adds a
    /// run for a builtin route, so an entry added here and not there would
    /// leave only the kind's hub edge. `impact::up`'s
    /// `every_dispatching_builtin_on_a_typed_receiver_is_a_run_site` pins the
    /// listed 20 end to end; this pins that the list is the whole catalog.
    #[test]
    fn every_object_running_builtin_starts_its_object() {
        let mut n = 0;
        for (id, d) in DISPATCHING_BUILTINS {
            let DispatchingBuiltin::Run(
                k @ (ObjectKind::Page
                | ObjectKind::Report
                | ObjectKind::XmlPort
                | ObjectKind::Query),
            ) = d
            else {
                continue;
            };
            let (_, method) = id.split_once("::").expect("Prefix::method");
            assert!(
                crate::program::resolve::dataset::starts_object(*k, method),
                "{id} does not start its {k:?}"
            );
            n += 1;
        }
        assert_eq!(n, 20, "the impact::up end-to-end test lists 20 cases");
    }

    #[test]
    fn coverage_guard_min_membership() {
        // Guard against accidentally empty/truncated sets after regen.
        // Key sets sizes from JSON source:
        let total = JSONOBJECT.len()
            + RECORDREF.len()
            + RECORD.len()
            + HTTPCLIENT.len()
            + XML.len()
            + FIELDREF.len();
        assert!(
            total >= 200,
            "catalog must have ≥200 entries across key sets; got {total}"
        );
    }

    // -- Enum catalog split (Task 4, receiver-closure-and-arg-increments plan) --

    /// VALUE-instance surface: AsInteger/Names/Ordinals resolve; FromInteger
    /// is ABSENT (MS Learn: static-only — see `ENUM_VALUE`'s doc).
    #[test]
    fn enum_value_surface_has_asinteger_names_ordinals_not_frominteger() {
        let kind = FrameworkKind::Enum;
        assert!(member_builtin(
            MemberCatalogKind::Framework(&kind),
            "asinteger"
        ));
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "names"));
        assert!(member_builtin(
            MemberCatalogKind::Framework(&kind),
            "ordinals"
        ));
        assert!(!member_builtin(
            MemberCatalogKind::Framework(&kind),
            "frominteger"
        ));
    }

    /// TYPE-static surface: FromInteger/Names/Ordinals resolve; AsInteger is
    /// ABSENT (round-2 closer, BINDING — see `ENUM_TYPE_STATIC`'s doc).
    #[test]
    fn enum_type_static_surface_has_frominteger_names_ordinals_not_asinteger() {
        let kind = FrameworkKind::EnumTypeStatic;
        assert!(member_builtin(
            MemberCatalogKind::Framework(&kind),
            "frominteger"
        ));
        assert!(member_builtin(MemberCatalogKind::Framework(&kind), "names"));
        assert!(member_builtin(
            MemberCatalogKind::Framework(&kind),
            "ordinals"
        ));
        assert!(!member_builtin(
            MemberCatalogKind::Framework(&kind),
            "asinteger"
        ));
    }

    #[test]
    fn enum_type_static_builtin_id_format() {
        let kind = FrameworkKind::EnumTypeStatic;
        let id = member_builtin_id(MemberCatalogKind::Framework(&kind), "frominteger").unwrap();
        assert_eq!(id.0, "EnumTypeStatic::frominteger");
    }
}
