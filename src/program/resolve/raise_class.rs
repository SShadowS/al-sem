//! ENG-345: whether a platform call raises an error by itself, one class per builtin, the ONE
//! home of it. `program::model::call_raises` reads a call's arguments by it.
//!
//! Measured on BC 28 on Linux and on Windows, with the same results, each call with input that
//! fits and input that does not. Calls to a refused address: on Linux only.

use super::edge::BuiltinId;

/// What makes a call of a builtin raise an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaiseClass {
    /// Nothing: no error for the input that could have made one.
    Never,
    /// The engine has a fact of its own for it (a record operation, `ReadFrom`, an XmlPort).
    Elsewhere,
    /// No value in the code decides it: no network, or a method that is there to raise.
    OnData,
    /// The values of these arguments: one written in code is a coding mistake if it fails, any
    /// other may be one that fails.
    ByArgument(&'static [u32]),
    /// The name of a new XML node, argument 0, read as [`Self::ByArgument`]. Which type of node it
    /// is decides too, and the kind `Xml` does not say it (`call_raises::class_to_mark`).
    XmlName,
    /// What the receiver, or the storage, holds, which is not followed: also a key or an index
    /// written in code may be missing there, or be there already.
    Value,
    /// As [`Self::Value`], but the first one always exists.
    ButFirst,
    /// Only a coding mistake.
    Coding,
    /// The language itself: a text or date function, a value too long. A `no` does not count
    /// these.
    Language,
    /// As [`Self::Language`], but a `no` names the call when this argument, a filter text, is not
    /// written in code.
    FilterText(u32),
    /// A value for a field known only at run time: a `no` names the call.
    RangeValue,
    /// The name of a number sequence. One written in code may be missing in the database all the
    /// same (measured): a `no` names the call.
    Sequence,
    /// Not measured: a `no` names the call.
    NotMeasured,
}

/// The class of builtin `b`; `None` for one the table does not name
/// (`builtin_write_txn_class_is_total` holds every catalog entry classed here too).
pub fn builtin_raise_class(b: &BuiltinId) -> Option<RaiseClass> {
    use RaiseClass as C;
    let Some((kind, method)) = b.0.split_once("::") else {
        // A bare global: `CopyStr`, `CalcDate`, `Evaluate`, `Error` ...
        return Some(C::Language);
    };
    Some(match (kind, method) {
        // `SetFilter` is an operation of its own (`l5::not_checked` reads its text).
        ("Record" | "RecordRef", "setview" | "setposition") => C::FilterText(0),
        ("Record", _) => C::Elsewhere,

        // The table, and the company when one is given: one that does not exist raises (measured).
        ("RecordRef", "open") => C::ByArgument(&[0, 2]),
        // Which fields and keys there are, the table decides. Every one has a first.
        ("RecordRef", "field") => C::Value,
        ("RecordRef", "fieldindex" | "keyindex") => C::ButFirst,
        ("RecordRef", "settable") => C::Coding,
        (
            "RecordRef",
            "addlink" | "addloadfields" | "copy" | "copylinks" | "count" | "countapprox" | "delete"
            | "deleteall" | "deletelink" | "deletelinks" | "find" | "findfirst" | "findlast"
            | "findset" | "get" | "getbysystemid" | "init" | "insert" | "isempty" | "locktable"
            | "modify" | "next" | "rename" | "reset" | "setloadfields" | "truncate",
        ) => C::Elsewhere,
        (
            "RecordRef",
            "arefieldsloaded"
            | "ascending"
            | "caption"
            | "changecompany"
            | "clearmarks"
            | "close"
            | "currentcompany"
            | "currentkey"
            | "currentkeyindex"
            | "duplicate"
            | "fieldcount"
            | "fieldexist"
            | "filtergroup"
            | "fullyqualifiedname"
            | "getfilters"
            | "getposition"
            | "gettable"
            | "getview"
            | "hasfilter"
            | "haslinks"
            | "isdirty"
            | "istemporary"
            | "keycount"
            | "loadfields"
            | "mark"
            | "markedonly"
            | "name"
            | "number"
            | "readconsistency"
            | "readisolation"
            | "readpermission"
            | "recordid"
            | "recordlevellocking"
            | "securityfiltering"
            | "setautocalcfields"
            | "setpermissionfilter"
            | "setrecfilter"
            | "systemcreatedatno"
            | "systemcreatedbyno"
            | "systemidno"
            | "systemmodifiedatno"
            | "systemmodifiedbyno"
            | "writepermission",
        ) => C::NotMeasured,

        ("FieldRef", "testfield" | "fielderror") => C::OnData,
        // `value` without an argument only reads; an assignment is no call.
        ("FieldRef", "validate") => C::Value,
        ("FieldRef", "calcfield") => C::Coding,
        ("FieldRef", "setfilter") => C::FilterText(0),
        ("FieldRef", "setrange") => C::RangeValue,
        (
            "FieldRef",
            "active"
            | "calcsum"
            | "caption"
            | "class"
            | "enumvaluecount"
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
            | "type"
            | "value",
        ) => C::NotMeasured,

        ("KeyRef", "fieldindex") => C::ButFirst,
        ("KeyRef", "active" | "fieldcount" | "record") => C::NotMeasured,

        ("JsonObject", "get" | "replace" | "selecttoken") => C::Value,
        ("JsonObject", "add") => C::Value,
        ("JsonObject", "remove" | "writeto") => C::Never,
        (
            "JsonObject",
            "getarray" | "getbiginteger" | "getboolean" | "getbyte" | "getchar" | "getdate"
            | "getdatetime" | "getdecimal" | "getduration" | "getinteger" | "getobject"
            | "getoption" | "gettext" | "gettime",
        ) => C::Value,
        (
            "JsonObject",
            "astoken" | "clone" | "contains" | "keys" | "path" | "readfromyaml" | "selecttokens"
            | "values" | "writetoyaml" | "writewithsecretsto",
        ) => C::NotMeasured,

        ("JsonToken" | "JsonValue" | "JsonArray" | "JsonObject", "readfrom") => C::Elsewhere,
        ("JsonToken", "asarray" | "asobject" | "asvalue") => C::Value,
        ("JsonToken" | "JsonArray" | "JsonValue", "selecttoken") => C::Value,
        (
            "JsonToken",
            "clone" | "isarray" | "isobject" | "isvalue" | "path" | "selecttokens" | "writeto",
        ) => C::NotMeasured,

        ("JsonArray", "get" | "set" | "insert") => C::Value,
        // The typed ones also raise for an element of another type.
        (
            "JsonArray",
            "getarray" | "getbiginteger" | "getboolean" | "getbyte" | "getchar" | "getdate"
            | "getdatetime" | "getdecimal" | "getduration" | "getinteger" | "getobject"
            | "getoption" | "gettext" | "gettime" | "removeat",
        ) => C::Value,
        (
            "JsonArray",
            "add" | "astoken" | "clone" | "count" | "indexof" | "path" | "selecttokens" | "writeto",
        ) => C::NotMeasured,

        (
            "JsonValue",
            "asbiginteger" | "asboolean" | "asbyte" | "aschar" | "ascode" | "asdate" | "asdatetime"
            | "asdecimal" | "asduration" | "asinteger" | "asoption" | "astext" | "astime",
        ) => C::Value,
        (
            "JsonValue",
            "astoken"
            | "clone"
            | "isnull"
            | "isundefined"
            | "path"
            | "setvalue"
            | "setvaluetonull"
            | "setvaluetoundefined"
            | "writeto",
        ) => C::NotMeasured,

        ("List", "get" | "set" | "insert") => C::Value,
        ("List", "getrange" | "removeat" | "removerange") => C::Value,
        ("List", "indexof" | "remove") => C::Never,
        ("List", "add" | "addrange" | "contains" | "count" | "lastindexof" | "reverse") => {
            C::NotMeasured
        }
        ("Dictionary", "add" | "get") => C::Value,
        ("Dictionary", "remove" | "set") => C::Never,
        // Raises for a text key that is too long (measured on Windows).
        ("Dictionary", "containskey") => C::Language,
        ("Dictionary", "count" | "keys" | "values") => C::NotMeasured,

        ("IsolatedStorage", "get") => C::Value,
        ("IsolatedStorage", "contains" | "delete" | "set" | "setencrypted") => C::NotMeasured,

        ("HttpClient", "delete" | "get" | "patch" | "post" | "put" | "send") => C::OnData,
        ("HttpClient", "setbaseaddress") => C::ByArgument(&[0]),
        (
            "HttpClient",
            "addcertificate"
            | "clear"
            | "defaultrequestheaders"
            | "getbaseaddress"
            | "timeout"
            | "usedefaultnetworkwindowsauthentication"
            | "useresponsecookies"
            | "useservercertificatevalidation"
            | "usewindowsauthentication",
        ) => C::NotMeasured,
        ("HttpRequestMessage", "setrequesturi") => C::ByArgument(&[0]),
        // A bad name raises, and so does a bad value (a line break, no media type).
        ("HttpHeaders", "add") => C::ByArgument(&[0, 1]),
        ("HttpHeaders", "remove") => C::Never,
        ("HttpContent", "readas") => C::Never,

        ("Xml", "get" | "selectsinglenode") => C::Value,
        ("Xml", "readfrom") => C::ByArgument(&[0]),
        ("Xml", "selectnodes") => C::Never,
        ("Xml", "getroot") => C::Value,
        // Every type of node is an `XmlNode`, also one never set.
        ("Xml", "asxmlnode") => C::Never,
        ("Xml", m) if m.starts_with("asxml") => C::Value,
        ("Xml", "create" | "createnamespacedeclaration") => C::XmlName,

        ("NumberSequence", "current" | "next") => C::Sequence,
        ("TextBuilder", "insert" | "remove") => C::Language,
        ("Text", _) => C::Language,
        ("System", _) => C::Language,
        ("XmlPortInstance", _) => C::Elsewhere,

        // Kinds of which no method, or only the ones above, are measured.
        (
            "HttpRequestMessage"
            | "HttpResponseMessage"
            | "HttpContent"
            | "HttpHeaders"
            | "InStream"
            | "OutStream"
            | "TextBuilder"
            | "BigText"
            | "SecretText"
            | "Xml"
            | "Date"
            | "DateTime"
            | "Time"
            | "Duration"
            | "Guid"
            | "Blob"
            | "Media"
            | "Notification"
            | "ErrorInfo"
            | "RecordId"
            | "ModuleInfo"
            | "DataTransfer"
            | "SessionSettings"
            | "FilterPageBuilder"
            | "File"
            | "FileUpload"
            | "NumberSequence"
            | "Version"
            | "Scalar"
            | "Dialog"
            | "PageInstance"
            | "ReportInstance"
            | "RequestPage"
            | "QueryInstance"
            | "Session"
            | "NavApp"
            | "Database"
            | "TaskScheduler"
            | "CompanyProperty"
            | "SessionInformation"
            | "ProductName"
            | "Enum"
            | "EnumTypeStatic",
            _,
        ) => C::NotMeasured,
        _ => return None,
    })
}

/// Whether a call of `b` with `args` arguments gives a value of its own, so it raises wherever it
/// stands. Any other call that raises gives an optional Boolean: used, it is `false` instead.
pub fn builtin_gives_value(b: &BuiltinId, args: usize) -> bool {
    let Some((kind, method)) = b.0.split_once("::") else {
        return true;
    };
    match (kind, method) {
        ("RecordRef" | "FieldRef" | "KeyRef" | "NumberSequence", _) => true,
        ("List" | "Dictionary", "get") => args < 2,
        ("List", "getrange") => args < 3,
        ("JsonObject" | "JsonArray", m) => m != "get" && m.starts_with("get"),
        ("Xml", "create" | "createnamespacedeclaration") => true,
        // Never measured, and they make a value of data: a `no` names them.
        ("Enum" | "EnumTypeStatic", "frominteger") | ("Version", "create") => true,
        ("JsonToken" | "JsonValue" | "Xml", m) => m.starts_with("as"),
        _ => false,
    }
}
