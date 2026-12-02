interface "IDep"
{
    procedure OnM();
    procedure OnM2();
}

codeunit 53200 "Dep Runner"
{
    procedure RunM(I: Interface "IDep")
    begin
        I.OnM();
    end;

    procedure RunM2(I: Interface "IDep")
    begin
        I.OnM2();
    end;
}
