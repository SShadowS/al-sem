// beyond-1B.3b Task 4 fixtures — `<Framework>.<Prop|Method()>` compound-receiver
// resolution (see `infer_receiver_type_for_expr`/`infer_compound_member_receiver`,
// `src/program/resolve/receiver.rs`) + `this.<rest>` self-scoped stripping
// (`infer_this_member`). One PROCEDURE per scenario so `edges_for_object_routine`
// can isolate each call obligation cleanly, mirroring
// `tests/r0-corpus/ws-compound-call-result/`'s layout (Task 3).
codeunit 51101 "CF Caller"
{
    // `this.StatusWindow.Open()` (fixture c) addresses this OBJECT GLOBAL —
    // `this.` deliberately never sees locals/params (see `infer_this_member`'s
    // doc), only globals like this one.
    var
        StatusWindow: Dialog;

    // ---- POSITIVES ------------------------------------------------------

    // (a) `Response: HttpResponseMessage` → `Content()` (real AL zero-arg
    // method, table-verified against methods-auto/httpresponsemessage) →
    // `HttpContent` — `ReadAs` (a real HttpContent member) must resolve via
    // the ordinary Framework(HttpContent) catalog route.
    procedure TestHttpResponseContent()
    var
        Response: HttpResponseMessage;
        Body: Text;
    begin
        Response.Content().ReadAs(Body);
    end;

    // (b) `JToken: JsonToken` → `AsObject()` (table-verified) → `JsonObject`
    // — `Get` (a real JsonObject member) must resolve via the Framework
    // (JsonObject) catalog route.
    procedure TestJsonTokenAsObject()
    var
        JToken: JsonToken;
        Found: JsonToken;
    begin
        JToken.AsObject().Get('key', Found);
    end;

    // (c) `this`-strip: `StatusWindow` resolved against the OBJECT-GLOBAL-only
    // self scope (never `routine.params`/`routine.locals`) → `Framework(Dialog)`
    // — `Open` (a real Dialog member) must resolve via the catalog route.
    procedure TestThisStripDialogWindow()
    begin
        this.StatusWindow.Open();
    end;

    // ---- NEGATIVES (all must stay honest Unknown) ------------------------

    // (d) Base not a known framework type: `Foo` is not declared anywhere
    // reachable from this object — the recursive base-typing declines, so the
    // whole chain declines.
    procedure TestBaseNotFramework()
    var
        Body: Text;
    begin
        Foo.Content().ReadAs(Body);
    end;

    // (e) Table-miss: `Response` types `Framework(HttpResponseMessage)` but
    // `"Bar"` is not a table entry for that kind — fail-closed (never
    // fabricate a returned kind for an unlisted member).
    procedure TestTableMiss()
    var
        Response: HttpResponseMessage;
        Body: Text;
    begin
        Response.Bar().ReadAs(Body);
    end;

    // (f) REBASELINE (receiver-closure plan v2.1 Task 2): parens are OPTIONAL
    // on a zero-arg AL procedure call, so `Response.Content` (no parens) is
    // the SAME call as `Response.Content()` — the table's `(HttpResponseMessage,
    // "content", true, 0)` method-form entry now resolves via the
    // parens-optional fallback (`zero_arg_aware_lookup`), exactly like the
    // parens'd form (fixture a). PREVIOUSLY named
    // `TestWrongFormPropertyInsteadOfMethod` and asserted `Unknown` under the
    // false premise "AL procedures ALWAYS require parens" — corrected here.
    procedure TestParensLessPropertyFormResolvesToMethod()
    var
        Response: HttpResponseMessage;
        Body: Text;
    begin
        Response.Content.ReadAs(Body);
    end;

    // (g) Wrong ARITY: `Response.Content(X)` (1 arg) never matches the
    // table's arity-0 entry.
    procedure TestWrongArity()
    var
        Response: HttpResponseMessage;
        X: HttpContent;
        Body: Text;
    begin
        Response.Content(X).ReadAs(Body);
    end;

    // (h) A base whose recursion mis-types: `Response.Bar()` is itself a
    // table-miss (declines to Unknown), so the OUTER `.Content()` hop's base
    // is Unknown (not Framework) — the whole chain declines, proving a
    // mis-typed intermediate hop propagates rather than resetting to a guess.
    procedure TestRecursionMistype()
    var
        Response: HttpResponseMessage;
        Body: Text;
    begin
        Response.Bar().Content().ReadAs(Body);
    end;

    // (i) A same-named member on a NON-framework type must NOT hit the table:
    // `Cust: Record "CF Customer"` types `Record{..}`, not `Framework` — the
    // table lookup never engages (short-circuited by the Framework-only
    // guard), even though `"content"` happens to be a valid HttpResponseMessage
    // table member.
    procedure TestSameNamedMemberOnNonFrameworkBase()
    var
        Cust: Record "CF Customer";
        Body: Text;
    begin
        Cust.Content().ReadAs(Body);
    end;

    // (j) Record-field member-of-member: `Rec.BlobField.CreateOutStream()`.
    // `Rec` types `Record{..}`, not `Framework`, so THIS table
    // (`framework_return_kind`) never engages — but the record-field-chains
    // plan's Task 3 landed a SEPARATE mechanism (`ResolveIndex::
    // field_in_table` + the new non-method `Member` arm in
    // `infer_compound_member_receiver`) that DOES type `BlobField` (a real
    // `Blob` field on "CF Customer", declared below) as `Framework(Blob)` —
    // `CreateOutStream` is a real Blob catalog member, so this now resolves
    // `Evidence::Catalog`. Pre-Task-3 this stayed `Unknown` (deferred); see
    // `tests/r0-corpus/ws-record-field-chain/` for the dedicated fixture set.
    procedure TestRecordFieldResolvesFrameworkBlob()
    var
        Rec: Record "CF Customer";
    begin
        Rec.BlobField.CreateOutStream();
    end;
}
