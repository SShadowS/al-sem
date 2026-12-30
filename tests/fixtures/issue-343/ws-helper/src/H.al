table 50343 "H Canoe"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Color; Text[100]) { }
        field(3; Seats; Integer) { }
    }
    keys { key(PK; "No.") { } }

    // Saves the receiver in every arm.
    // One arm leaves right after its save.
    procedure StoreSelf()
    begin
        case Seats of
            2:
                begin
                    Modify(true);
                    exit;
                end;
            else
                Modify();
        end;
    end;
}

codeunit 50343 "H Boathouse"
{
    var
        SharedCanoe: Record "H Canoe";
        SharedSpare: Record "H Canoe";

    // ---- the plain helpers --------------------------------------------------

    // Leaves the record dirty.
    local procedure Paint(var Canoe: Record "H Canoe")
    begin
        Canoe.Validate(Color, 'red');
    end;

    // Saves in both arms; the second save sits in an `if` condition.
    local procedure Store(var Canoe: Record "H Canoe")
    begin
        if Canoe.Seats > 2 then
            Canoe.Modify(true)
        else
            if not Canoe.Modify() then Error('the rack is full');
    end;

    // Reads the record only.
    local procedure IsRed(var Canoe: Record "H Canoe"): Boolean
    begin
        exit(Canoe.Color = 'red');
    end;

    // ---- which paths of the caller reach the save ---------------------------

    procedure PlainHelper()                  // no d39 (a field assignment between changes nothing)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        Canoe.Seats := 3;
        Store(Canoe);
    end;

    procedure ExitBeforeHelper(Closed: Boolean) // d39 (one path leaves before the save)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        if Closed then
            exit;
        Store(Canoe);
    end;

    procedure SaveInOtherArm(Rainy: Boolean) // d39 (the save runs only when the call did not)
    var
        Canoe: Record "H Canoe";
    begin
        if not Rainy then
            Paint(Canoe)
        else
            Store(Canoe);
    end;

    local procedure StoreAndCount(var Canoe: Record "H Canoe"): Integer
    begin
        Canoe.Modify();
        exit(2);
    end;

    procedure ForHeader()                    // d39 (the `for` bound runs once, before the body)
    var
        Canoe: Record "H Canoe";
        Coat: Integer;
    begin
        for Coat := 1 to StoreAndCount(Canoe) do
            Paint(Canoe);
    end;

    procedure TernaryShape(Rainy: Boolean)   // d39 (only one ternary alternative runs)
    var
        Canoe: Record "H Canoe";
        Stored: Integer;
    begin
        Paint(Canoe);
        Stored := Rainy ? 0 : StoreAndCount(Canoe);
    end;

    procedure AssertErrorShape()             // d39 (a caught error: the path goes on)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        asserterror Error('the river is closed');
    end;

    // ---- a guard on the value the dirtying call returned ----------------------

    // Returns true: untouched. Returns false: painted.
    local procedure HasColor(var Canoe: Record "H Canoe"): Boolean
    begin
        if Canoe.Color <> '' then
            exit(true);
        Canoe.Validate(Color, 'blue');
        exit(false);
    end;

    procedure GuardOnCleanValue()            // no d39 (it leaves only when the callee left the record clean)
    var
        Canoe: Record "H Canoe";
    begin
        if HasColor(Canoe) then
            exit;
        Store(Canoe);
    end;

    procedure GuardOnDirtyValue()            // d39 (it leaves when the callee painted)
    var
        Canoe: Record "H Canoe";
    begin
        if not HasColor(Canoe) then
            exit;
        Store(Canoe);
    end;

    procedure ExitWithCall(Closed: Boolean): Boolean // d39 (the call is the exit value)
    var
        Canoe: Record "H Canoe";
    begin
        if Closed then
            exit(HasColor(Canoe));
        Store(Canoe);
    end;

    // Pass 1 paints (false); "No." stays blank, so pass 2 gets true and leaves with pass 1's write.
    procedure LoopGuard()                    // d39
    var
        Canoe: Record "H Canoe";
    begin
        while Canoe."No." = '' do
            if HasColor(Canoe) then
                exit;
        Store(Canoe);
    end;

    // Painted whatever it returns: no value is the clean one.
    local procedure PaintThenAnswer(var Canoe: Record "H Canoe"): Boolean
    begin
        Canoe.Validate(Color, 'green');
        if Canoe.Seats > 2 then
            exit(true);
        exit(false);
    end;

    procedure GuardNeverClean()              // d39
    var
        Canoe: Record "H Canoe";
    begin
        if PaintThenAnswer(Canoe) then
            exit;
        Store(Canoe);
    end;

    // Returns false: only reads ran, two built-in ones and a helper that makes no dirt.
    local procedure RepaintRed(var Canoe: Record "H Canoe"): Boolean
    begin
        if Canoe.IsEmpty() or (Canoe.TableCaption() = '') or not IsRed(Canoe) then
            exit(false);
        Canoe.Validate(Color, 'dark red');
        exit(true);
    end;

    procedure GuardWithCleanHelper()         // no d39
    var
        Canoe: Record "H Canoe";
    begin
        if not RepaintRed(Canoe) then
            exit;
        Store(Canoe);
    end;

    // Returns true after a call on the record that painted it.
    local procedure PaintByReceiver(var Canoe: Record "H Canoe"; OneCoat: Boolean): Boolean
    begin
        Canoe.PaintSelf();
        if OneCoat then
            exit(true);
        Canoe.Validate(Color, 'white');
        exit(false);
    end;

    procedure ReceiverInClean(OneCoat: Boolean) // d39 (OneCoat = true: painted by PaintSelf, then exit)
    var
        Canoe: Record "H Canoe";
    begin
        if PaintByReceiver(Canoe, OneCoat) then
            exit;
        Store(Canoe);
    end;

    local procedure AskToPaintSelf(var Canoe: Record "H Canoe")
    begin
        Canoe.PaintSelf();
    end;

    // The same, with the call on the record inside a wrapper.
    local procedure PaintByWrapper(var Canoe: Record "H Canoe"; OneCoat: Boolean): Boolean
    begin
        AskToPaintSelf(Canoe);
        if OneCoat then
            exit(true);
        Canoe.Validate(Color, 'grey');
        exit(false);
    end;

    procedure WrappedReceiverInClean(OneCoat: Boolean) // d39
    var
        Canoe: Record "H Canoe";
    begin
        if PaintByWrapper(Canoe, OneCoat) then
            exit;
        Store(Canoe);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnBeforePaint(var Canoe: Record "H Canoe"; var IsHandled: Boolean)
    begin
    end;

    // Returns false after a `var` publisher, whose subscriber may have painted.
    local procedure PaintUnlessHandled(var Canoe: Record "H Canoe"): Boolean
    var
        IsHandled: Boolean;
    begin
        OnBeforePaint(Canoe, IsHandled);
        if IsHandled then
            exit(false);
        Canoe.Validate(Color, 'yellow');
        exit(true);
    end;

    procedure PublisherInClean()             // d39
    var
        Canoe: Record "H Canoe";
    begin
        if not PaintUnlessHandled(Canoe) then
            exit;
        Store(Canoe);
    end;

    local procedure SwapForPainted(var Canoe: Record "H Canoe")
    var
        Painted: Record "H Canoe";
    begin
        Painted.Validate(Color, 'black');
        Canoe := Painted;
    end;

    // Returns false after a helper replaced the record with a dirty one.
    local procedure PaintOrSwap(var Canoe: Record "H Canoe"; Swap: Boolean): Boolean
    begin
        if Swap then begin
            SwapForPainted(Canoe);
            exit(false);
        end;
        Canoe.Validate(Color, 'brown');
        exit(true);
    end;

    procedure AssignInHelperClean(Swap: Boolean) // d39
    var
        Canoe: Record "H Canoe";
    begin
        if not PaintOrSwap(Canoe, Swap) then
            exit;
        Store(Canoe);
    end;

    // Returns false after a whole-record assignment of its own.
    local procedure PaintOrTake(var Canoe: Record "H Canoe"; Spare: Record "H Canoe"; Take: Boolean): Boolean
    begin
        if Take then begin
            Canoe := Spare;
            exit(false);
        end;
        Canoe.Validate(Color, 'pink');
        exit(true);
    end;

    procedure AssignDirectClean(Spare: Record "H Canoe"; Take: Boolean) // d39
    var
        Canoe: Record "H Canoe";
    begin
        if not PaintOrTake(Canoe, Spare, Take) then
            exit;
        Store(Canoe);
    end;

    // ---- what the saving helper does ----------------------------------------

    // Saves on one path only.
    local procedure StoreWhenAsked(var Canoe: Record "H Canoe"; Asked: Boolean)
    begin
        if Asked then
            Canoe.Modify();
    end;

    procedure HelperOnOnePath()              // d39
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreWhenAsked(Canoe, true);
    end;

    // Leaves before its save on one path; no publisher in it.
    local procedure StoreUnlessTold(var Canoe: Record "H Canoe"; Skip: Boolean)
    begin
        if Skip then
            exit;
        Canoe.Modify();
    end;

    procedure EarlyExitHelper(Skip: Boolean) // d39
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreUnlessTold(Canoe, Skip);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnBeforeStore(var Canoe: Record "H Canoe"; var IsHandled: Boolean)
    begin
    end;

    local procedure StoreUnlessHandled(var Canoe: Record "H Canoe")
    var
        IsHandled: Boolean;
    begin
        OnBeforeStore(Canoe, IsHandled);
        if IsHandled then
            exit;
        Canoe.Modify();
    end;

    procedure IsHandledHelper()              // d39 (a subscriber may skip the save)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreUnlessHandled(Canoe);
    end;

    local procedure StoreAfterEvent(var Canoe: Record "H Canoe")
    var
        IsHandled: Boolean;
    begin
        OnBeforeStore(Canoe, IsHandled);
        Canoe.Modify();
    end;

    procedure PublisherBeforeSave()          // d39 (a subscriber may reload or replace the record, F5)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreAfterEvent(Canoe);
    end;

    // Saves on every path, but Init drops the caller's write first (OP1).
    local procedure BlankAndStore(var Canoe: Record "H Canoe")
    begin
        Canoe.Init();
        Canoe.Insert();
    end;

    procedure HelperReinits()                // d39
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        BlankAndStore(Canoe);
    end;

    [TryFunction]
    local procedure TryStore(var Canoe: Record "H Canoe")
    begin
        Canoe.Modify();
    end;

    procedure TryHelperShape()               // d39 (the errors of a [TryFunction] helper are caught)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        if TryStore(Canoe) then;
    end;

    procedure ReceiverCall()                 // no d39 (a table procedure saves its Rec)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        Canoe.StoreSelf();
    end;

    procedure AliasSave(Spare: Record "H Canoe") // d39 (the receiver is also passed by var)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        Canoe.StoreAlias(Canoe, Spare);
    end;

    // ---- how deep the saving helper is ----------------------------------------

    // Saves on every path through a helper of its own.
    local procedure StoreQuietly(var Canoe: Record "H Canoe")
    begin
        Store(Canoe);
    end;

    procedure NestedHelper()                 // no d39
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreQuietly(Canoe);
    end;

    local procedure StoreOneDown(var Canoe: Record "H Canoe")
    begin
        Canoe.Modify();
    end;

    local procedure StoreTwoDown(var Canoe: Record "H Canoe")
    begin
        StoreOneDown(Canoe);
    end;

    local procedure StoreThreeDown(var Canoe: Record "H Canoe")
    begin
        StoreTwoDown(Canoe);
    end;

    local procedure StoreFourDown(var Canoe: Record "H Canoe")
    begin
        StoreThreeDown(Canoe);
    end;

    procedure ThreeLevels()                  // no d39 (the save is 3 helpers down)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreThreeDown(Canoe);
    end;

    procedure FourLevels()                   // d39 (4 helpers down: past the bound)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        StoreFourDown(Canoe);
    end;

    // ---- what happens between the call and the save ---------------------------

    procedure PreservingHelper()             // no d39 (the helper between provably leaves the record be)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        if IsRed(Canoe) then;
        Store(Canoe);
    end;

    local procedure IsRedAfterCaughtError(var Canoe: Record "H Canoe"): Boolean
    begin
        asserterror Error('no paint left');
        exit(Canoe.Color = 'red');
    end;

    procedure AssertInHelper()               // d39 (the helper between holds an asserterror)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        if IsRedAfterCaughtError(Canoe) then;
        Store(Canoe);
    end;

    procedure CallerReloads()                // d39 (the caller reloads before the helper saves)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        if Canoe.FindLast() then;
        Store(Canoe);
    end;

    local procedure TakeOver(var Canoe: Record "H Canoe"; Spare: Record "H Canoe")
    begin
        Canoe := Spare;
    end;

    procedure IndirectReplace(Spare: Record "H Canoe") // d39 (a helper replaces the record)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        TakeOver(Canoe, Spare);
        Store(Canoe);
    end;

    local procedure NewCanoe() Result: Record "H Canoe"
    begin
        Result.Seats := 1;
    end;

    procedure AssignFromCall()               // d39 (`Canoe := <call>` replaces the record)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        Canoe := NewCanoe();
        Store(Canoe);
    end;

    procedure ReassignInLoop(Spare: Record "H Canoe") // d39 (pass 2's `Canoe := Spare` drops pass 1's write)
    var
        Canoe: Record "H Canoe";
        Coat: Integer;
    begin
        for Coat := 1 to 2 do begin
            Canoe := Spare;
            Paint(Canoe);
        end;
        Store(Canoe);
    end;

    local procedure ReplaceShared()
    begin
        SharedCanoe := SharedSpare;
    end;

    procedure GlobalTouch()                  // d39 (a call that does not pass the global still reaches it)
    begin
        Paint(SharedCanoe);
        ReplaceShared();
        Store(SharedCanoe);
    end;

    // ---- a save that inserts --------------------------------------------------

    local procedure AddToRack(var Canoe: Record "H Canoe")
    begin
        Canoe.Insert();
    end;

    procedure InsertingHelper()              // no d39 (an insert saves the record too)
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        AddToRack(Canoe);
    end;

    // The insert is the condition of an `if` with nothing after `then`.
    local procedure TryRack(var Canoe: Record "H Canoe")
    begin
        if Canoe.Insert(true) then;
    end;

    procedure InsertInCondition()            // no d39
    var
        Canoe: Record "H Canoe";
    begin
        Paint(Canoe);
        TryRack(Canoe);
    end;

    // ---- `repeat` loops -------------------------------------------------------

    procedure RepeatGuard()                  // d39 (as LoopGuard: a later pass leaves with the first one's write)
    var
        Canoe: Record "H Canoe";
    begin
        repeat
            if HasColor(Canoe) then
                exit;
        until Canoe."No." <> '';
        Store(Canoe);
    end;

    procedure ReassignInRepeat(Spare: Record "H Canoe") // d39 (as ReassignInLoop)
    var
        Canoe: Record "H Canoe";
        Coat: Integer;
    begin
        repeat
            Canoe := Spare;
            Paint(Canoe);
            Coat += 1;
        until Coat = 2;
        Store(Canoe);
    end;

    // ---- called by the table extension ----------------------------------------

    procedure StoreRow(var Canoe: Record "H Canoe")
    begin
        Canoe.Modify();
    end;

    procedure PaintRow(var Canoe: Record "H Canoe")
    begin
        Canoe.Validate(Color, 'orange');
    end;
}
