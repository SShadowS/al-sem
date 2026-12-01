namespace Ns; // ENG-163 fixture: declared field references (spec 2026-11-24, section 8).
// Hand counts, written before the first run (one row per naming node):
//   "DR Item".Code       30 references in 7 objects, 1 candidate:
//     calc-formula-filter-value 10 (Total: field(Code) and field(filter(Code));
//       Cnt, Ex, Mx, Mn, Av, Lk, NsSum, NsCnt one each),
//     table-relation-target 4 ("Item No.", "Item Ref" by the one-field key,
//       "No." branch 3 of 3, the DR Card control C10),
//     column 11 (DR Card C1 C2 C4 C5 C6 C7 C8, DR Plain P1, DR Cond K1,
//       DR Card Ext E1 E2), request-page-column 1 (DR Report2 R2),
//     link-value 4 (part Lines 2, actions A1 and A2);
//     candidates: DR Arms A1 (source-table-differs-by-arm),
//       DR Nowhere N1 gives no row (its table resolves nowhere; 2026-11-27).
//   "DR Entry"."Entry No."  2 (implied primary key: "Entry Ref", the
//       table extension's modify(Name)).
//   "DR Entry"."Item Code"  13 references, 1 candidate: calc-formula-filter 9,
//       table-relation-target 1 ("No." branch 1), link-filter 2 (part Lines,
//       action A1), column 1 (DR Lines L1); candidate: action A2
//       (linked-page-not-resolved).
//   "DR Entry".Amount     6 calc-formula-source (Total, Mx, Mn, Av, Lk, NsSum).
//   "DR Pair".A           1 reference ("No." branch 2), 1 candidate
//       ("Pair Ref": relation-key-field-not-decided). "Item Table" was a
//       target-reading-ambiguous candidate too (read as table "DR Pair" of a
//       namespace "DR Item"); since sol r10 a table reading needs that
//       namespace, and none is declared: only the field reading stands.
//   "DR Item"."DR Pair"   1 reference ("Item Table", the field reading).
//   "DR Item"."Ext Code"  2 (a table-extension field): DR Card C9 column, "Ext Ref" relation.
//   "DR Item".Name        2 (DR Card C10 column, "No." branch 3 filter).
//   "DR Line".Type        2 table-relation-condition (branches 1 and 2).
table 50200 "DR Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
        field(3; "Code Filter"; Code[20]) { FieldClass = FlowFilter; }
        field(4; Total; Decimal)
        {
            FieldClass = FlowField;
            CalcFormula = sum("DR Entry".Amount where("Item Code" = field(Code), Code2 = field(filter(Code)), Code3 = field(upperlimit("Code Filter")), Code4 = field(upperlimit(filter("Code Filter"))), Code5 = const('X'), Code6 = filter(<> '')));
        }
        field(5; Cnt; Integer) { FieldClass = FlowField; CalcFormula = count("DR Entry" where("Item Code" = field(Code))); }
        field(6; Ex; Boolean) { FieldClass = FlowField; CalcFormula = exist("DR Entry" where("Item Code" = field(Code))); }
        field(7; Mx; Decimal) { FieldClass = FlowField; CalcFormula = max("DR Entry".Amount where("Item Code" = field(Code))); }
        field(8; Mn; Decimal) { FieldClass = FlowField; CalcFormula = min("DR Entry".Amount where("Item Code" = field(Code))); }
        field(9; Av; Decimal) { FieldClass = FlowField; CalcFormula = average("DR Entry".Amount where("Item Code" = field(Code))); }
        field(10; Lk; Decimal) { FieldClass = FlowField; CalcFormula = lookup("DR Entry".Amount where("Item Code" = field(Code))); }
        field(11; NsSum; Decimal) { FieldClass = FlowField; CalcFormula = sum(Ns."DR Entry".Amount where("Item Code" = field(Code))); }
        field(12; NsCnt; Integer) { FieldClass = FlowField; CalcFormula = count(Ns."DR Entry" where("Item Code" = field(Code))); }
        field(13; "DR Pair"; Code[20]) { }
    }
    keys
    {
        key(PK; Code) { Clustered = true; }
    }
}

table 50201 "DR Entry"
{
    fields
    {
        field(1; "Entry No."; Integer) { }
        field(2; "Item Code"; Code[20]) { }
        field(3; Amount; Decimal) { }
        field(4; Code2; Code[20]) { }
        field(5; Code3; Code[20]) { }
        field(6; Code4; Code[20]) { }
        field(7; Code5; Code[20]) { }
        field(8; Code6; Code[20]) { }
    }
    keys
    {
        key(PK; "Entry No.") { Clustered = true; }
    }
}

table 50202 "DR Pair"
{
    fields
    {
        field(1; A; Code[20]) { }
        field(2; B; Code[20]) { }
    }
    keys
    {
        key(PK; A, B) { Clustered = true; }
    }
}

table 50203 "DR Line"
{
    fields
    {
        field(1; "Item No."; Code[20]) { TableRelation = "DR Item".Code; }
        field(2; "Item Ref"; Code[20]) { TableRelation = "DR Item"; }
        field(3; "Pair Ref"; Code[20]) { TableRelation = "DR Pair"; }
        field(4; Type; Option) { OptionMembers = A,B,C; }
        field(5; Desc; Text[50]) { }
        field(6; "No."; Code[20])
        {
            TableRelation = if (Type = const(A)) "DR Entry"."Item Code" where(Code2 = field("Item No.")) else if (Type = const(B)) "DR Pair".A else "DR Item".Code where(Name = field(Desc));
        }
        field(7; "Entry Ref"; Integer) { TableRelation = Ns."DR Entry"; }
        field(8; "Item Table"; Code[20]) { TableRelation = "DR Item"."DR Pair"; }
        field(9; "Ext Ref"; Code[20]) { TableRelation = "DR Item"."Ext Code"; }
    }
    keys
    {
        key(PK; "Item No.") { Clustered = true; }
    }
}

tableextension 50204 "DR Item Ext" extends "DR Item"
{
    fields
    {
        field(50; "Ext Code"; Code[20]) { }
        modify(Name) { TableRelation = "DR Entry"; }
    }
}
