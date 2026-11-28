// gen-al-var-params (ENG-135): offline generator of the var-ness of every AL platform method's
// parameters, read from the AL compiler's own symbols, emitted as
// src/program/resolve/platform_var_params.rs.
//
// Each built-in class (`*ClassTypeSymbol` in Microsoft.Dynamics.Nav.CodeAnalysis.dll: System for the
// global methods, Dialog, Database, Table for records, InStream, JsonObject, ...) is read through its
// static `Instance`; the generic Dictionary and List through a compiled parameter of each (their
// members sit on the parameter type's BaseType). Every method overload's IParameterSymbol.IsVar is
// read. A method name maps to the argument positions that ANY overload of that name, on ANY class,
// takes as `var`: a call site may not know its receiver's type or overload, so the union is the
// sound answer to "may this call write argument k".
//
// ENG-173: with a third path it also writes the Table (Record) class's method overloads with each
// parameter's kind (src/program/resolve/platform_record_sigs.rs): which calls the platform method
// can take, so the resolver knows when a table procedure of the same name is the only binding.
//
// Run manually from the repo root (not in CI or cargo):
//   dotnet run --project tools/gen-al-var-params/gen.csproj -- <alc compiler dir> src/program/resolve/platform_var_params.rs src/program/resolve/platform_record_sigs.rs
// The compiler dir is alc's tools/net10.0/any (the one holding Microsoft.Dynamics.Nav.CodeAnalysis.dll).
using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using Microsoft.Dynamics.Nav.CodeAnalysis;
using Microsoft.Dynamics.Nav.CodeAnalysis.Syntax;

class Program
{
    static int Main(string[] args)
    {
        if (args.Length != 2 && args.Length != 3)
        {
            Console.Error.WriteLine("usage: gen-al-var-params <alc compiler dir> <output .rs> [<record sigs .rs>]");
            return 2;
        }
        var dir = args[0];
        AppDomain.CurrentDomain.AssemblyResolve += (_, e) =>
        {
            var p = Path.Combine(dir, new AssemblyName(e.Name).Name + ".dll");
            return File.Exists(p) ? Assembly.LoadFrom(p) : null;
        };
        var rc = Run(dir, args[1]);
        if (rc != 0 || args.Length == 2) return rc;
        return WriteRecordSigs(dir, args[2]);
    }

    // ENG-173: a platform parameter's kind, as the resolver checks an argument against it. A
    // `Joker` named `Field…` takes a field of the record (BC 28.4: a literal, a Text variable or
    // an integer is refused, ENG-173's joker probe); any other `Joker` takes a value (a RecordRef
    // is refused).
    static string Kind(IParameterSymbol p)
    {
        var k = p.ParameterType.NavTypeKind.ToString();
        switch (k)
        {
            case "Joker": return p.Name.StartsWith("Field", StringComparison.Ordinal) ? "Field" : "Value";
            case "Boolean": return "Boolean";
            case "Integer": return "Integer";
            case "BigInteger": return "BigInteger";
            case "Decimal": return "Decimal";
            case "String": case "Text": case "Code": case "Label": case "TextConst": return "Text";
            case "Guid": return "Guid";
            case "Table": return "Record";
            case "AnyEnum": return "Enum";
            default: return "Other";
        }
    }

    // ENG-173: the AL type keyword a declared parameter spells for this platform type, when one
    // does (a table procedure with exactly an overload's types HIDES it, alc AL0524, BC 28.4);
    // null for a type no declaration spells the same way (`String`, `Joker`, `Table`, ...).
    static string AlKeyword(IParameterSymbol p)
    {
        switch (p.ParameterType.NavTypeKind.ToString())
        {
            case "Boolean": return "boolean";
            case "Integer": return "integer";
            case "BigInteger": return "biginteger";
            case "Decimal": return "decimal";
            case "Text": return "text";
            case "Code": return "code";
            case "Guid": return "guid";
            default: return null;
        }
    }

    static int WriteRecordSigs(string dir, string output)
    {
        var asm = typeof(Compilation).Assembly;
        var t = asm.GetTypes().Single(x => x.Name == "TableClassTypeSymbol" && !x.IsNested);
        var inst = t.GetProperty("Instance", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            ?.GetValue(null) ?? throw new Exception("TableClassTypeSymbol has no Instance");
        var byName = new SortedDictionary<string, List<string>>(StringComparer.Ordinal);
        int n = 0;
        foreach (var m in MembersOf(inst).OfType<IMethodSymbol>())
        {
            n++;
            var ps = m.Parameters.OrderBy(p => p.Ordinal).Select(p =>
                $"P {{ kind: K::{Kind(p)}, optional: {(p.IsOptional ? "true" : "false")}, variadic: {(IsParams(p) ? "true" : "false")}, al: {(AlKeyword(p) is string k ? $"Some({Quote(k)})" : "None")} }}");
            var name = m.Name.ToLowerInvariant();
            if (!byName.TryGetValue(name, out var list)) byName[name] = list = new List<string>();
            list.Add("&[" + string.Join(", ", ps) + "]");
        }
        var version = FileVersionInfo(Path.Combine(dir, "Microsoft.Dynamics.Nav.CodeAnalysis.dll"));
        var sb = new StringBuilder();
        sb.Append("// @generated by tools/gen-al-var-params (ENG-173). Do not edit by hand: re-run the generator.\n");
        sb.Append($"// Source: Microsoft.Dynamics.Nav.CodeAnalysis.dll {version}; the Table class: {n} overloads,\n");
        sb.Append($"// {byName.Count} method names.\n\n");
        sb.Append("//! Every platform Record method (lowercase) with its overloads' parameters, read from the AL\n");
        sb.Append("//! compiler's own symbols. Sorted by name for a binary search.\n\n");
        sb.Append("use super::{ParamKind as K, PlatformParam as P};\n\n");
        sb.Append("pub(crate) static PLATFORM_RECORD_SIGS: &[(&str, &[&[P]])] = &[\n");
        foreach (var kv in byName)
            sb.Append($"    ({Quote(kv.Key)}, &[{string.Join(", ", kv.Value)}]),\n");
        sb.Append("];\n");
        File.WriteAllText(output, sb.ToString());
        Console.Error.WriteLine($"Table: {n} overloads, {byName.Count} names -> {output}");
        return 0;
    }

    static IEnumerable<object> MembersOf(object typeSymbol)
    {
        var gm = typeSymbol.GetType().GetMethod("GetMembers",
            BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance, Type.EmptyTypes);
        return ((IEnumerable)gm.Invoke(typeSymbol, null)).Cast<object>();
    }

    // method name (lowercase) -> var positions, and the counts for the header.
    static readonly SortedDictionary<string, ulong> VarPositions = new(StringComparer.Ordinal);
    static readonly SortedSet<string> AllNames = new(StringComparer.Ordinal);
    // ENG-139: method name (lowercase) -> the non-`var` positions of a by-reference kind.
    static readonly SortedDictionary<string, ulong> RefPositions = new(StringComparer.Ordinal);
    // ENG-139: "Class.Method<TAB>position<TAB>kind", the measurement plan (every non-`var`
    // by-reference parameter, each to be measured or compiler-proved before it may say "no write").
    static readonly SortedSet<string> ByRefPlan = new(StringComparer.Ordinal);
    // ENG-139: the NavTypeKinds a parameter receives as a copy (alc 18.0.41's kinds for non-`var`
    // platform parameters, read 2026-11-28): numbers, text, dates and times, Boolean, Guid,
    // RecordId, SecretText, and Option/Enum and the platform's enum-like types. A kind not in this
    // list counts as by-reference (fail-safe).
    static readonly HashSet<string> ValueKinds = new(StringComparer.Ordinal)
    {
        "AnyEnum", "AuditCategory", "BigInteger", "Boolean", "Byte", "Char", "ClientType", "Code",
        "DataClassification", "DataScope", "Date", "DateFormula", "DateTime", "Decimal", "Duration",
        "ErrorType", "Guid", "Integer", "IsolationLevel", "Label", "NotificationScope", "ObjectType",
        "Option", "PageBackgroundTaskErrorLevel", "PromptMode", "RecordId", "ReportFormat",
        "ReportLayoutType", "SecretText", "SecurityOperationResult", "String", "TableConnectionType",
        "TelemetryScope", "Text", "TextConst", "TextEncoding", "Time", "TransactionType", "Verbosity",
        "WebServiceActionResultCode",
    };
    static string cls = "";
    // ENG-139: "Class.Method<TAB>position" -> evidence, read from byref-overrides.tsv beside this
    // file: a by-reference position measured (or compiler-proved) NOT to write. Every row must
    // match a parameter the compiler still has, or the generator refuses.
    static readonly Dictionary<string, string> Overrides = new(StringComparer.Ordinal);
    static readonly HashSet<string> OverridesUsed = new(StringComparer.Ordinal);

    static void ReadOverrides()
    {
        // Run from the repo root (the header's command line).
        var path = Path.Combine("tools", "gen-al-var-params", "byref-overrides.tsv");
        foreach (var line in File.ReadAllLines(path))
        {
            if (line.Length == 0 || line.StartsWith("#")) continue;
            var f = line.Split('\t');
            if (f.Length != 4 || f[2] != "no-write")
                throw new Exception($"byref-overrides.tsv: want Class.Method<TAB>position<TAB>no-write<TAB>evidence: {line}");
            Overrides[$"{f[0]}\t{f[1]}"] = f[3];
        }
    }
    static int overloads, classes;

    static void Read(IEnumerable<object> members)
    {
        classes++;
        foreach (var m in members.OfType<IMethodSymbol>())
        {
            overloads++;
            var name = m.Name.ToLowerInvariant();
            AllNames.Add(name);
            ulong mask = 0;
            ulong refMask = 0;
            foreach (var p in m.Parameters)
            {
                if (!p.IsVar)
                {
                    // ENG-139: a non-`var` parameter of a kind not copied by value (a record, a
                    // RecordRef, an array, a stream, a Variant, any object handle, or a kind this
                    // list does not know) hands the platform the caller's object: it may write a
                    // REFERENCE argument (`RecordRef.SetTable(Rec)` fills Rec, though its symbol
                    // has no IsVar). Fail-safe: only the value kinds below are left out.
                    var kind = p.ParameterType.NavTypeKind.ToString();
                    var key = $"{cls}.{m.Name}\t{p.Ordinal}";
                    if (!ValueKinds.Contains(kind) && Overrides.ContainsKey(key))
                    {
                        // Measured or compiler-proved not to write (byref-overrides.tsv).
                        OverridesUsed.Add(key);
                        continue;
                    }
                    if (!ValueKinds.Contains(kind))
                    {
                        if (p.Ordinal >= 64) throw new Exception($"{m.Name}: by-reference parameter {p.Ordinal} past 63");
                        refMask |= IsParams(p) ? ulong.MaxValue << p.Ordinal : 1UL << p.Ordinal;
                        ByRefPlan.Add($"{cls}.{m.Name}\t{p.Ordinal}\t{kind}");
                    }
                    continue;
                }
                if (p.Ordinal >= 64) throw new Exception($"{m.Name}: var parameter {p.Ordinal} past 63");
                // A variadic `var` parameter (`Dialog.Open(String; var Variable1 ...)`,
                // `ReportInstance.CreateTotals(var Var1; var Var2 ...)`: alc gives AL0130 for a
                // literal at every later position too) makes every position from it on `var`.
                // `IsParams` is not on the public interface, so it is read by reflection.
                mask |= IsParams(p) ? ulong.MaxValue << p.Ordinal : 1UL << p.Ordinal;
            }
            VarPositions.TryGetValue(name, out var had);
            VarPositions[name] = had | mask;
            RefPositions.TryGetValue(name, out var hadRef);
            RefPositions[name] = hadRef | refMask;
        }
    }

    static int Run(string dir, string output)
    {
        ReadOverrides();
        var asm = typeof(Compilation).Assembly;
        // Every type must load: a class that failed to load would be silently unread (Fable).
        var types = asm.GetTypes();
        // Abstract bases every class derives from, and the interface type's base: no members.
        var bases = new HashSet<string> { "Language", "GenericLanguage", "I" };
        var unread = new List<string>();
        foreach (var t in types.Where(t => t.Name.EndsWith("ClassTypeSymbol") && !t.IsNested).OrderBy(t => t.Name))
        {
            var name = t.Name.Substring(0, t.Name.Length - "ClassTypeSymbol".Length);
            var inst = t.GetProperty("Instance", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
                ?.GetValue(null);
            cls = name;
            if (inst != null) Read(MembersOf(inst));
            else if (!bases.Contains(name)) unread.Add(name);
        }
        // Generic classes, through a compiled parameter of each (no symbol packages needed). The
        // element type is a by-reference one (ENG-139, sol r1): with `Integer` every element
        // parameter (`List.Contains(T)`, `Dictionary.Add(K, V)`'s V) read as a value kind and
        // got no by-reference bit, though a `List of [JsonObject]` hands the object itself. A
        // Dictionary key is always a simple type, so it stays `Integer`. Var-ness does not depend
        // on the element type.
        var generic = new (string cls, string decl)[]
        {
            ("Dictionary", "Dictionary of [Integer, JsonObject]"),
            ("List", "List of [JsonObject]"),
        };
        var src = "codeunit 50135 \"VarParams Probe\"\n{\n    procedure P(" +
                  string.Join("; ", generic.Select((g, i) => $"P{i}: {g.decl}")) + ")\n    begin\n    end;\n}\n";
        var tree = SyntaxTree.ParseObjectText(src);
        var comp = Compilation.Create("probe", "RC", new Version(1, 0, 0, 0), null, null, new[] { tree },
            null, null, null, null, false, default);
        var model = comp.GetSemanticModel(tree);
        var ps = tree.GetRoot(default).DescendantNodes().OfType<ParameterSyntax>().ToList();
        for (int i = 0; i < generic.Length; i++)
        {
            var ty = ((IParameterSymbol)model.GetDeclaredSymbol(ps[i], default)).ParameterType;
            var baseType = ty.GetType()
                .GetProperty("BaseType", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance)
                .GetValue(ty);
            cls = generic[i].cls;
            Read(MembersOf(baseType));
            unread.Remove(generic[i].cls);
        }
        var stale = Overrides.Keys.Where(k => !OverridesUsed.Contains(k)).ToList();
        if (stale.Count > 0)
        {
            // An override for a parameter the compiler no longer has (or no longer by-reference)
            // would silently say nothing: refuse.
            Console.Error.WriteLine("byref-overrides.tsv names no by-reference parameter: " + string.Join("; ", stale));
            return 1;
        }
        if (unread.Count > 0)
        {
            // A class whose methods are not read could hide a writer: refuse rather than emit
            // an unsound table.
            Console.Error.WriteLine("unread classes: " + string.Join(", ", unread));
            return 1;
        }

        var version = FileVersionInfo(Path.Combine(dir, "Microsoft.Dynamics.Nav.CodeAnalysis.dll"));
        var writers = VarPositions.Count(kv => kv.Value != 0);
        var refWriters = RefPositions.Count(kv => kv.Value != 0);
        var sb = new StringBuilder();
        sb.Append("// @generated by tools/gen-al-var-params (ENG-135, ENG-139). Do not edit by hand: re-run the generator.\n");
        sb.Append($"// Source: Microsoft.Dynamics.Nav.CodeAnalysis.dll {version}; {classes} classes, {overloads} method\n");
        sb.Append($"// overloads, {AllNames.Count} method names, {writers} of them with a `var` parameter, {refWriters}\n");
        sb.Append("// with a non-`var` parameter of a by-reference kind.\n\n");
        sb.Append("//! Every AL platform method name (lowercase) with, per argument position (bit k = argument k,\n");
        sb.Append("//! 0-based), whether some overload of it, on some built-in class, takes it as `var` (first mask),\n");
        sb.Append("//! and whether one takes it non-`var` as a kind not copied by value (second mask, ENG-139: a\n");
        sb.Append("//! record, RecordRef, array, stream, Variant or other object handle), read from the AL\n");
        sb.Append("//! compiler's own symbols. Sorted by name for a binary search.\n\n");
        sb.Append("pub(crate) static PLATFORM_VAR_PARAMS: &[(&str, u64, u64)] = &[\n");
        foreach (var name in AllNames)
            sb.Append($"    ({Quote(name)}, 0x{VarPositions[name]:x}, 0x{RefPositions[name]:x}),\n");
        sb.Append("];\n");
        File.WriteAllText(output, sb.ToString());
        // ENG-139: the measurement plan beside the table.
        var plan = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(output)) ?? ".", "platform_byref_params.tsv");
        File.WriteAllText(plan,
            "# @generated by tools/gen-al-var-params (ENG-139): every non-`var` platform parameter of a by-reference\n" +
            $"# kind (Microsoft.Dynamics.Nav.CodeAnalysis.dll {version}). Each says \"may write\" until measured.\n" +
            "# class.method\tposition\tkind\n" + string.Join("\n", ByRefPlan) + "\n");
        Console.Error.WriteLine($"{classes} classes, {overloads} overloads, {AllNames.Count} names, {writers} writers, {refWriters} by-reference -> {output}, {plan}");
        return 0;
    }

    static bool IsParams(IParameterSymbol p)
    {
        var prop = p.GetType().GetProperty("IsParams",
            BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
        if (prop == null)
            throw new Exception($"{p.GetType().Name} has no IsParams: the compiler's API moved");
        return (bool)prop.GetValue(p);
    }

    static string Quote(string s) => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";

    static string FileVersionInfo(string path) =>
        System.Diagnostics.FileVersionInfo.GetVersionInfo(path).FileVersion ?? "unknown";
}
