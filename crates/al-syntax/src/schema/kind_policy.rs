// @generated starter (one-time) then HAND-OWNED — edit freely; the exhaustive
// match (no wildcard) is the loudness gate: a new RawKind variant makes this
// match non-exhaustive -> `cargo check` fails -> the kind must be triaged.

use crate::raw::RawKind;

/// How the lowerer treats a raw kind. `class_of` is the loudness gate; actual
/// descent lives in the per-context lowerer (via the typed nodes), so this is
/// intentionally coarse: Trivia (keywords/comments — never lowered), Recovery
/// (tree-sitter ERROR), Structural (everything the lowerer may route).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Class {
    Trivia,
    Recovery,
    Structural,
}

/// What a `preproc_*` node says about the builds of what it holds (ENG-1177: two readers took
/// members in a node they didn't know for members of every build).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum PreprocRole {
    /// `#if` arms round whole things (members, statements, list items) or round a part no `#endif`
    /// shares (a preamble): each is in its arm's builds only. `lower::is_preproc_wrapper` is this role.
    Arms,
    /// The same, but an arm also cuts the braces of the member round it, or that member's header,
    /// and members may follow the `#endif` inside the node: those are in every build.
    CutArms,
    /// The arms hold parts of ONE construct (a header, a statement, a `begin`): each reader takes it
    /// by name, and code no reader knows is untrusted (`lower_stmt`).
    Split,
    /// A directive, its condition, or a mark: nothing of a build stands in it.
    Mark,
}

/// The decision for each `preproc_*` kind. `None` for every other kind, and for a new `preproc_*`
/// kind until it is decided here: `every_preproc_kind_is_decided` fails then.
pub fn preproc_role(k: RawKind) -> Option<PreprocRole> {
    use PreprocRole as R;
    Some(match k {
        RawKind::PreprocConditional
        | RawKind::PreprocConditionalActions
        | RawKind::PreprocConditionalArguments
        | RawKind::PreprocConditionalArrayDimensions
        | RawKind::PreprocConditionalAttributeArgs
        | RawKind::PreprocConditionalBaseClause
        | RawKind::PreprocConditionalBaseObject
        | RawKind::PreprocConditionalCaptionSubfields
        | RawKind::PreprocConditionalCase
        | RawKind::PreprocConditionalCasePatterns
        | RawKind::PreprocConditionalControladdin
        | RawKind::PreprocConditionalDataset
        | RawKind::PreprocConditionalExpressionTail
        | RawKind::PreprocConditionalExtends
        | RawKind::PreprocConditionalFieldListItems
        | RawKind::PreprocConditionalFieldgroups
        | RawKind::PreprocConditionalFields
        | RawKind::PreprocConditionalImplValues
        | RawKind::PreprocConditionalImplements
        | RawKind::PreprocConditionalKeys
        | RawKind::PreprocConditionalLabelAttributes
        | RawKind::PreprocConditionalLabels
        | RawKind::PreprocConditionalLayout
        | RawKind::PreprocConditionalLayoutMixed
        | RawKind::PreprocConditionalLinkValues
        | RawKind::PreprocConditionalListElements
        | RawKind::PreprocConditionalMlPairs
        | RawKind::PreprocConditionalModifier
        | RawKind::PreprocConditionalMoveArgs
        | RawKind::PreprocConditionalMoveElements
        | RawKind::PreprocConditionalNamespacePairs
        | RawKind::PreprocConditionalObject
        | RawKind::PreprocConditionalObjectIdName
        | RawKind::PreprocConditionalObjectName
        | RawKind::PreprocConditionalOperand
        | RawKind::PreprocConditionalOptionMembers
        | RawKind::PreprocConditionalOrderByFields
        | RawKind::PreprocConditionalParameters
        | RawKind::PreprocConditionalPermissions
        | RawKind::PreprocConditionalProcedureHeader
        | RawKind::PreprocConditionalProcedurePreamble
        | RawKind::PreprocConditionalPropertyValue
        | RawKind::PreprocConditionalPropertyValueSequence
        | RawKind::PreprocConditionalQuery
        | RawKind::PreprocConditionalRendering
        | RawKind::PreprocConditionalReport
        | RawKind::PreprocConditionalReportLabelAttributes
        | RawKind::PreprocConditionalReturn
        | RawKind::PreprocConditionalReturnType
        | RawKind::PreprocConditionalSortingFields
        | RawKind::PreprocConditionalStatement
        | RawKind::PreprocConditionalTableFieldOpen
        | RawKind::PreprocConditionalTableRelation
        | RawKind::PreprocConditionalTriggerPreamble
        | RawKind::PreprocConditionalVar
        | RawKind::PreprocConditionalVarBlock
        | RawKind::PreprocConditionalVarNames
        | RawKind::PreprocConditionalWhere
        | RawKind::PreprocConditionalXmlport
        // An arm that goes on with the `var` section before the `#if`, then whole members.
        | RawKind::PreprocSplitVarSectionTail => R::Arms,

        RawKind::PreprocSplitBraceClose
        | RawKind::PreprocSplitBraceCloseIfOnly
        | RawKind::PreprocSplitContainerReopen
        | RawKind::PreprocSplitReportBraceClose
        | RawKind::PreprocSplitReportDataitemHeader
        | RawKind::PreprocSplitReportDataitemOpenOverEndif
        // An arm holds whole fields, a header and the first members of its body.
        | RawKind::PreprocSplitTableFieldOpen => R::CutArms,

        // Headers of one object, routine, field, key, part or `modify`, one attribute, one property.
        RawKind::PreprocSplitAttribute
        | RawKind::PreprocSplitDeclaration
        | RawKind::PreprocSplitField
        | RawKind::PreprocSplitKey
        | RawKind::PreprocSplitModify
        | RawKind::PreprocSplitPart
        | RawKind::PreprocSplitPermissionsProperty
        | RawKind::PreprocSplitProcedure
        | RawKind::PreprocSplitProcedurePreamble
        | RawKind::PreprocSplitTableField
        | RawKind::PreprocSplitTriggerPreamble
        // Code.
        | RawKind::PreprocFragmentedElseTail
        | RawKind::PreprocGuardedStatement
        | RawKind::PreprocOperandPrefix
        | RawKind::PreprocSplitBlockCloseAfterEndif
        | RawKind::PreprocSplitBlockEndInElse
        | RawKind::PreprocSplitCallStatement
        | RawKind::PreprocSplitCaseBranch
        | RawKind::PreprocSplitCaseEndBranch
        | RawKind::PreprocSplitCaseExtended
        | RawKind::PreprocSplitCaseStatementEnd
        | RawKind::PreprocSplitCodeBlockEnd
        | RawKind::PreprocSplitCodeBlockOverEndif
        | RawKind::PreprocSplitCompleteBody
        | RawKind::PreprocSplitElseBeginOverEndif
        | RawKind::PreprocSplitIfBeginAsymmetric
        | RawKind::PreprocSplitIfBeginElse
        | RawKind::PreprocSplitIfElseStatement
        | RawKind::PreprocSplitIfStatement
        | RawKind::PreprocSplitIfThenBegin
        | RawKind::PreprocSplitIfThenBeginElseShared
        | RawKind::PreprocSplitOpenStatement
        | RawKind::PreprocSplitParenClose
        | RawKind::PreprocSplitProcedureBody => R::Split,

        RawKind::PreprocAndExpression
        | RawKind::PreprocClose
        | RawKind::PreprocDefine
        | RawKind::PreprocElif
        | RawKind::PreprocElse
        | RawKind::PreprocEndif
        | RawKind::PreprocEndregion
        | RawKind::PreprocIf
        | RawKind::PreprocNotExpression
        | RawKind::PreprocOpen
        | RawKind::PreprocOrExpression
        | RawKind::PreprocParenthesizedExpression
        // An `#if` with pragmas only in it.
        | RawKind::PreprocPragmaOnly
        | RawKind::PreprocRegion
        | RawKind::PreprocSplitBegin
        | RawKind::PreprocSplitEnd
        | RawKind::PreprocUndef => R::Mark,
        _ => return None,
    })
}

pub fn class_of(k: RawKind) -> Class {
    match k {
        // ---- Trivia: keyword tokens + comments ----
        // (v4.0.0 made ~70 more keywords named nodes — previously hidden pattern
        // tokens whose bytes reached no node. They carry no structure the lowerer
        // routes; field-based descent never sees them. AssignmentOperator is the
        // `:=` token itself: Assignment lowers via Left/Right fields only.)
        RawKind::ActionKeyword
        | RawKind::ActionrefKeyword
        | RawKind::AddKeyword
        | RawKind::AddafterKeyword
        | RawKind::AddbeforeKeyword
        | RawKind::AddfirstKeyword
        | RawKind::AddlastKeyword
        | RawKind::ArrayKeyword
        | RawKind::AsKeyword
        | RawKind::AscendingKeyword
        | RawKind::AssemblyKeyword
        | RawKind::AssignmentOperator
        | RawKind::ChartpartKeyword
        | RawKind::CodeKeyword
        | RawKind::CommentKeyword
        | RawKind::ConstKeyword
        | RawKind::ContentKeyword
        | RawKind::CreationKeyword
        | RawKind::CustomactionKeyword
        | RawKind::DatabaseKeyword
        | RawKind::DescendingKeyword
        | RawKind::DialogKeyword
        | RawKind::DictionaryKeyword
        | RawKind::EmbeddingKeyword
        | RawKind::FactboxesKeyword
        | RawKind::FieldKeyword
        | RawKind::FieldattributeKeyword
        | RawKind::FieldelementKeyword
        | RawKind::FileKeyword
        | RawKind::FileuploadactionKeyword
        | RawKind::IsKeyword
        | RawKind::LabelKeyword
        | RawKind::ListKeyword
        | RawKind::LockedKeyword
        | RawKind::LookupKeyword
        | RawKind::MaxlengthKeyword
        | RawKind::ModifyKeyword
        | RawKind::MoveafterKeyword
        | RawKind::MovebeforeKeyword
        | RawKind::MovefirstKeyword
        | RawKind::MovelastKeyword
        | RawKind::NavigationKeyword
        | RawKind::OptionKeyword
        | RawKind::OrderKeyword
        | RawKind::ProcessingKeyword
        | RawKind::PromotedKeyword
        | RawKind::PromptKeyword
        | RawKind::PromptguideKeyword
        | RawKind::PromptingKeyword
        | RawKind::PromptoptionsKeyword
        | RawKind::PublicKeyword
        | RawKind::RecordKeyword
        | RawKind::ReportingKeyword
        | RawKind::RolecenterKeyword
        | RawKind::SectionsKeyword
        | RawKind::SeparatorKeyword
        | RawKind::SessionKeyword
        | RawKind::SortingKeyword
        | RawKind::SystemKeyword
        | RawKind::SystemactionKeyword
        | RawKind::SystemactionsKeyword
        | RawKind::TabledataKeyword
        | RawKind::TableelementKeyword
        | RawKind::TestpageKeyword
        | RawKind::TestrequestpageKeyword
        | RawKind::TextKeyword
        | RawKind::TextattributeKeyword
        | RawKind::TextelementKeyword
        | RawKind::TypeKeyword
        | RawKind::UpperlimitKeyword
        | RawKind::ValueKeyword
        | RawKind::WhereKeyword
        | RawKind::ActionsKeyword
        | RawKind::AnalysisviewKeyword
        | RawKind::AnalysisviewsKeyword
        | RawKind::AreaKeyword
        | RawKind::AsserterrorKeyword
        | RawKind::BeginKeyword
        | RawKind::BreakKeyword
        | RawKind::CaseKeyword
        | RawKind::CodeunitKeyword
        | RawKind::ColumnKeyword
        | RawKind::Comment
        | RawKind::ContinueKeyword
        | RawKind::ControladdinKeyword
        | RawKind::CuegroupKeyword
        | RawKind::CustomizesKeyword
        | RawKind::DataitemKeyword
        | RawKind::DatasetKeyword
        | RawKind::DoKeyword
        | RawKind::DotnetKeyword
        | RawKind::DowntoKeyword
        | RawKind::ElementsKeyword
        | RawKind::ElseKeyword
        | RawKind::EndKeyword
        | RawKind::EntitlementKeyword
        | RawKind::EnumKeyword
        | RawKind::EnumextensionKeyword
        | RawKind::EventKeyword
        | RawKind::ExitKeyword
        | RawKind::ExtendsKeyword
        | RawKind::FieldgroupKeyword
        | RawKind::FieldgroupsKeyword
        | RawKind::FieldsKeyword
        | RawKind::FilterKeyword
        | RawKind::FixedKeyword
        | RawKind::ForKeyword
        | RawKind::ForeachKeyword
        | RawKind::GridKeyword
        | RawKind::GroupKeyword
        | RawKind::IfKeyword
        | RawKind::ImplementsKeyword
        | RawKind::InKeyword
        | RawKind::InterfaceKeyword
        | RawKind::InternalKeyword
        | RawKind::KeyKeyword
        | RawKind::KeysKeyword
        | RawKind::LabelsKeyword
        | RawKind::LayoutKeyword
        | RawKind::LocalKeyword
        | RawKind::MultilineComment
        | RawKind::NamespaceKeyword
        | RawKind::ObjectTypeKeyword
        | RawKind::OfKeyword
        | RawKind::PageKeyword
        | RawKind::PagecustomizationKeyword
        | RawKind::PageextensionKeyword
        | RawKind::PartKeyword
        | RawKind::PermissionsetKeyword
        | RawKind::PermissionsetextensionKeyword
        | RawKind::ProcedureKeyword
        | RawKind::ProfileKeyword
        | RawKind::ProfileextensionKeyword
        | RawKind::ProtectedKeyword
        | RawKind::QueryKeyword
        | RawKind::RenderingKeyword
        | RawKind::RepeatKeyword
        | RawKind::RepeaterKeyword
        | RawKind::ReportKeyword
        | RawKind::ReportextensionKeyword
        | RawKind::RequestpageKeyword
        | RawKind::SchemaKeyword
        | RawKind::SystempartKeyword
        | RawKind::TableKeyword
        | RawKind::TableextensionKeyword
        | RawKind::TemporaryKeyword
        | RawKind::ThenKeyword
        | RawKind::ToKeyword
        | RawKind::TriggerKeyword
        | RawKind::UntilKeyword
        | RawKind::UsercontrolKeyword
        | RawKind::UsingKeyword
        | RawKind::VarKeyword
        | RawKind::ViewKeyword
        | RawKind::ViewsKeyword
        | RawKind::WhileKeyword
        | RawKind::WithKeyword
        | RawKind::XmlportKeyword => Class::Trivia,

        // ---- Recovery ----
        RawKind::Error => Class::Recovery,

        // ---- Structural: declarations, statements, expressions, bodies,
        //      preprocessor nodes (lowerer owns descent / both #if-#else branches) ----
        RawKind::InExpression
        | RawKind::IsExpression
        | RawKind::AsExpression
        // v4.0.0 additions: filter operators became nodes (they carry semantic
        // text, like ComparisonOperator); the new preproc nodes are structural
        // like every other Preproc* (the lowerer owns descent).
        | RawKind::FilterOperator
        | RawKind::PreprocConditionalExpressionTail
        | RawKind::PreprocConditionalListElements
        | RawKind::PreprocParenthesizedExpression
        | RawKind::PreprocSplitCodeBlockOverEndif
        | RawKind::PreprocSplitElseBeginOverEndif
        // 2026-10 grammar `main` additions (still package v4.4.1). All carry
        // structure, none is a keyword: `qualified_name` is a TableRelation target
        // (B5), `namespace_value_list`/`namespace_pair` the name-keyed `Namespaces`
        // value (B4), and the rest are preproc shapes the lowerer owns descent of
        // (`preproc_conditional_property_value` is a whole-value `#if`, G6).
        | RawKind::QualifiedName
        | RawKind::NamespaceValueList
        | RawKind::NamespacePair
        | RawKind::PreprocConditionalArguments
        | RawKind::PreprocConditionalPropertyValue
        | RawKind::PreprocSplitBlockCloseAfterEndif
        | RawKind::PreprocSplitBlockEndInElse
        | RawKind::PreprocSplitContainerReopen
        | RawKind::PreprocSplitKey
        | RawKind::PreprocSplitModify
        | RawKind::PreprocSplitOpenStatement
        | RawKind::PreprocSplitPermissionsProperty
        | RawKind::PreprocSplitTableFieldOpen
        | RawKind::PreprocSplitVarSectionTail
        // v5.3.0 (9d155ee7, tree-sitter-al #44): preproc shapes the lowerer owns
        // descent of (GRM-04): a call's `)` (and `;`) in every `#if` arm, an `#if`
        // around a procedure's access modifier, a part/usercontrol header chosen per
        // arm, and a nested arm group of `preproc_split_table_field_open`.
        | RawKind::PreprocSplitParenClose
        | RawKind::PreprocConditionalModifier
        | RawKind::PreprocSplitPart
        | RawKind::PreprocConditionalTableFieldOpen
        // v5.4.0 (88bb6871, tree-sitter-al #43): an interface's `extends` list split
        // by `#if`; the lowerer owns descent (GRM-05).
        | RawKind::PreprocConditionalExtends
        // main 3752d75d (still package v5.4.0, tree-sitter-al #52): an attribute whose
        // brackets are cut by `#if`; the lowerer owns descent (GRM-06).
        | RawKind::PreprocSplitAttribute
        // main 6b5504fc (still package v5.4.0, tree-sitter-al PR 57): an extension's base
        // name alone chosen by `#if` (ENG-1211, `lower/unread_shapes.rs`).
        | RawKind::PreprocConditionalBaseObject
        // main 8abd83e3 (still package v5.4.0, tree-sitter-al PR 58): a header's name, number
        // and name, or `extends` with its base, chosen by `#if` (ENG-1237).
        | RawKind::PreprocConditionalBaseClause
        | RawKind::PreprocConditionalObjectIdName
        | RawKind::PreprocConditionalObjectName
        // Later 2026-10 `main` additions (8682cb5f, still package v4.4.1). Structure,
        // not keywords. `chartpart_section` is a page-layout part beside `part`/
        // `systempart` (deferred-work 32); `filter_group` is a parenthesised filter
        // inside a `filter_value` (31). `preproc_conditional_property_value_sequence`
        // is a property value made of several whole-value `#if` groups (B11). The
        // eight `preproc_conditional_*` list groups are an `#if` group standing
        // anywhere in a strict delimited list (B7b-1); the lowerer reads the
        // implements, key field-list, attribute-argument and variable-name groups
        // (see `lower/mod.rs`), and reads nothing of the other four lists.
        | RawKind::ChartpartSection
        | RawKind::FilterGroup
        | RawKind::PreprocConditionalPropertyValueSequence
        | RawKind::PreprocConditionalArrayDimensions
        | RawKind::PreprocConditionalAttributeArgs
        | RawKind::PreprocConditionalFieldListItems
        | RawKind::PreprocConditionalImplements
        | RawKind::PreprocConditionalMoveElements
        | RawKind::PreprocConditionalOrderByFields
        | RawKind::PreprocConditionalSortingFields
        | RawKind::PreprocConditionalVarNames
        // `main` 4d75846c (B7b-3, still package v4.4.1): a `moveafter`/`movebefore`/
        // `movefirst`/`movelast` header whose target or fixed `;` comes from an `#if`
        // group. Structure; the lowerer reads no move modification, so no arm.
        | RawKind::PreprocConditionalMoveArgs
        // `main` 960ed312 (B7b-2, still package v4.4.1): an `#if` group standing in
        // place of a whole operand, one `operand` per arm. Structure; the lowerer
        // reads one arm of it (`lower_expr`).
        | RawKind::PreprocConditionalOperand
        // Grammar 5.0.0 (`main` 18c988e8): `#if` groups in a routine header. All are
        // structure; the lowerer owns descent. `preproc_conditional_parameters` is
        // an `#if` group in a parameter list and `preproc_conditional_return` /
        // `preproc_conditional_return_type` a return clause chosen per arm (one arm
        // read, with a `SyntaxIssue`); `preproc_conditional_procedure_header` is a
        // nested group of headers in a `preproc_split_procedure` arm and
        // `preproc_split_trigger_preamble` a split trigger header (one routine per arm).
        | RawKind::PreprocConditionalParameters
        | RawKind::PreprocConditionalProcedureHeader
        | RawKind::PreprocConditionalReturn
        | RawKind::PreprocConditionalReturnType
        | RawKind::PreprocSplitTriggerPreamble
        // Grammar 5.1.0 (abc77b25). Structure; the lowerer owns descent. (5.2.0,
        // f8c6d8b6, added no kind: `preproc_pragma_only` gained parents only.)
        // `preproc_conditional_procedure_preamble` / `_trigger_preamble` are nested
        // groups of header + `var` section in a split preamble's arm (one routine per
        // arm, `header_arms`). The label/caption/ML/namespace groups are `#if` groups in
        // a label's attributes or text, a caption's attributes and an ML or `Namespaces`
        // pair list: a grouped label `Locked` makes the label no constant
        // (`label_value`); the rest the lowerer reads no arm of.
        | RawKind::PreprocConditionalProcedurePreamble
        | RawKind::PreprocConditionalTriggerPreamble
        | RawKind::PreprocConditionalLabelAttributes
        | RawKind::PreprocConditionalReportLabelAttributes
        | RawKind::PreprocConditionalCaptionSubfields
        | RawKind::PreprocConditionalMlPairs
        | RawKind::PreprocConditionalNamespacePairs
        | RawKind::ActionAreaSection
        | RawKind::ActionBody
        | RawKind::ActionDeclaration
        | RawKind::ActionGroupBody
        | RawKind::ActionGroupSection
        | RawKind::ActionrefDeclaration
        | RawKind::ActionsSection
        | RawKind::AddDatasetModification
        | RawKind::AddafterActionModification
        | RawKind::AddafterDatasetModification
        | RawKind::AddafterModification
        | RawKind::AddafterViewsModification
        | RawKind::AddbeforeActionModification
        | RawKind::AddbeforeDatasetModification
        | RawKind::AddbeforeModification
        | RawKind::AddbeforeViewsModification
        | RawKind::AddfirstActionModification
        | RawKind::AddfirstDatasetModification
        | RawKind::AddfirstFieldgroupModification
        | RawKind::AddfirstModification
        | RawKind::AddfirstViewsModification
        | RawKind::AdditiveExpression
        | RawKind::AddlastActionModification
        | RawKind::AddlastDatasetModification
        | RawKind::AddlastFieldgroupModification
        | RawKind::AddlastModification
        | RawKind::AddlastViewsModification
        | RawKind::AggregateFormula
        | RawKind::AggregateFunction
        | RawKind::AnalysisviewDeclaration
        | RawKind::AnalysisviewsBody
        | RawKind::AnalysisviewsSection
        | RawKind::AreaSection
        | RawKind::ArgumentList
        | RawKind::ArrayType
        | RawKind::AssemblyBody
        | RawKind::AssemblyDeclaration
        | RawKind::AsserterrorStatement
        | RawKind::AssignmentExpression
        | RawKind::AssignmentStatement
        | RawKind::AttributeArgumentList
        | RawKind::AttributeArguments
        | RawKind::AttributeContent
        | RawKind::AttributeItem
        | RawKind::BasicType
        | RawKind::BigintegerLiteral
        | RawKind::Boolean
        | RawKind::BreakStatement
        | RawKind::CalcFieldReference
        | RawKind::CallExpression
        | RawKind::CallStatement
        | RawKind::CaptionValue
        | RawKind::CaseBody
        | RawKind::CaseBranch
        | RawKind::CaseElseBranch
        | RawKind::CaseStatement
        | RawKind::CodeBlock
        | RawKind::CodeType
        | RawKind::CodeunitDeclaration
        | RawKind::ComparisonExpression
        | RawKind::ComparisonOperator
        | RawKind::ContinueStatement
        | RawKind::ControladdinBody
        | RawKind::ControladdinDeclaration
        | RawKind::CuegroupSection
        | RawKind::CustomactionDeclaration
        | RawKind::DatabaseReference
        | RawKind::DatasetBody
        | RawKind::DatasetModBody
        | RawKind::DatasetSection
        | RawKind::DateLiteral
        | RawKind::DatetimeLiteral
        | RawKind::Decimal
        | RawKind::DecimalRangeValue
        | RawKind::DeclarationBody
        | RawKind::DictionaryType
        | RawKind::DotnetAssemblyName
        | RawKind::DotnetBody
        | RawKind::DotnetDeclaration
        | RawKind::DotnetType
        | RawKind::ElementsBody
        | RawKind::ElementsSection
        | RawKind::ElseTableRelationFragment
        | RawKind::EmptyStatement
        | RawKind::EntitlementDeclaration
        | RawKind::EnumDeclaration
        | RawKind::EnumValueDeclaration
        | RawKind::EnumextensionDeclaration
        | RawKind::EventDeclaration
        | RawKind::ExitStatement
        | RawKind::FieldDeclaration
        | RawKind::FieldList
        | RawKind::FieldgroupDeclaration
        | RawKind::FieldgroupsBody
        | RawKind::FieldgroupsSection
        | RawKind::FieldsBody
        | RawKind::FieldsSection
        | RawKind::FileuploadactionDeclaration
        | RawKind::FilterValue
        | RawKind::FixedSection
        | RawKind::ForStatement
        | RawKind::ForeachStatement
        | RawKind::GridSection
        | RawKind::GroupSection
        | RawKind::Identifier
        | RawKind::IfStatement
        | RawKind::IfTableRelation
        | RawKind::ImplementationValue
        | RawKind::ImplementationValueList
        | RawKind::ImplementsClause
        | RawKind::Integer
        | RawKind::InterfaceBody
        | RawKind::InterfaceDeclaration
        | RawKind::InterfaceProcedure
        | RawKind::InterfaceProcedureSuffix
        | RawKind::KeyDeclaration
        | RawKind::KeysBody
        | RawKind::KeysSection
        | RawKind::KeywordIdentifier
        | RawKind::LabelAttribute
        | RawKind::LabelDeclaration
        | RawKind::LabelSection
        | RawKind::LabelsBody
        | RawKind::LabelsSection
        | RawKind::LayoutBody
        | RawKind::LayoutContainerBody
        | RawKind::LayoutSection
        | RawKind::LinkValue
        | RawKind::LinkValueList
        | RawKind::ListLiteral
        | RawKind::ListType
        | RawKind::LogicalExpression
        | RawKind::LookupFormula
        | RawKind::MemberExpression
        | RawKind::MemberTriggerName
        | RawKind::MlValueList
        | RawKind::MlValuePair
        | RawKind::ModifyActionModification
        | RawKind::ModifyModification
        | RawKind::MoveafterModification
        | RawKind::MovebeforeModification
        | RawKind::MovefirstModification
        | RawKind::MovelastModification
        | RawKind::MultiplicativeExpression
        | RawKind::NamespaceDeclaration
        | RawKind::NamespaceName
        | RawKind::ObjectReferenceType
        | RawKind::ObjectReferenceValue
        | RawKind::OptionMember
        | RawKind::OptionMemberList
        | RawKind::OptionType
        | RawKind::OrderByItem
        | RawKind::OrderByList
        | RawKind::PageDeclaration
        | RawKind::PageField
        | RawKind::PagecustomizationDeclaration
        | RawKind::PageextensionDeclaration
        | RawKind::Parameter
        | RawKind::ParameterList
        | RawKind::ParenthesizedExpression
        | RawKind::PartSection
        | RawKind::PermissionType
        | RawKind::PermissionsetDeclaration
        | RawKind::PermissionsetextensionDeclaration
        | RawKind::Pragma
        | RawKind::PreprocAndExpression
        | RawKind::PreprocClose
        | RawKind::PreprocConditional
        | RawKind::PreprocConditionalActions
        | RawKind::PreprocConditionalCase
        | RawKind::PreprocConditionalCasePatterns
        | RawKind::PreprocConditionalControladdin
        | RawKind::PreprocConditionalDataset
        | RawKind::PreprocConditionalFieldgroups
        | RawKind::PreprocConditionalFields
        | RawKind::PreprocConditionalImplValues
        | RawKind::PreprocConditionalKeys
        | RawKind::PreprocConditionalLabels
        | RawKind::PreprocConditionalLayout
        | RawKind::PreprocConditionalLayoutMixed
        | RawKind::PreprocConditionalLinkValues
        | RawKind::PreprocConditionalObject
        | RawKind::PreprocConditionalOptionMembers
        | RawKind::PreprocConditionalPermissions
        | RawKind::PreprocConditionalQuery
        | RawKind::PreprocConditionalRendering
        | RawKind::PreprocConditionalReport
        | RawKind::PreprocConditionalStatement
        | RawKind::PreprocConditionalTableRelation
        | RawKind::PreprocConditionalVar
        | RawKind::PreprocConditionalVarBlock
        | RawKind::PreprocConditionalWhere
        | RawKind::PreprocConditionalXmlport
        | RawKind::PreprocDefine
        | RawKind::PreprocElif
        | RawKind::PreprocElse
        | RawKind::PreprocEndif
        | RawKind::PreprocEndregion
        | RawKind::PreprocFragmentedElseTail
        | RawKind::PreprocGuardedStatement
        | RawKind::PreprocIf
        | RawKind::PreprocNotExpression
        | RawKind::PreprocOpen
        | RawKind::PreprocOperandPrefix
        | RawKind::PreprocOrExpression
        | RawKind::PreprocPragmaOnly
        | RawKind::PreprocRegion
        | RawKind::PreprocSplitBegin
        | RawKind::PreprocSplitBraceClose
        | RawKind::PreprocSplitBraceCloseIfOnly
        | RawKind::PreprocSplitCallStatement
        | RawKind::PreprocSplitCaseBranch
        | RawKind::PreprocSplitCaseEndBranch
        | RawKind::PreprocSplitCaseExtended
        | RawKind::PreprocSplitCaseStatementEnd
        | RawKind::PreprocSplitCodeBlockEnd
        | RawKind::PreprocSplitCompleteBody
        | RawKind::PreprocSplitDeclaration
        | RawKind::PreprocSplitEnd
        | RawKind::PreprocSplitField
        | RawKind::PreprocSplitIfBeginAsymmetric
        | RawKind::PreprocSplitIfBeginElse
        | RawKind::PreprocSplitIfElseStatement
        | RawKind::PreprocSplitIfStatement
        | RawKind::PreprocSplitIfThenBegin
        | RawKind::PreprocSplitIfThenBeginElseShared
        | RawKind::PreprocSplitProcedure
        | RawKind::PreprocSplitProcedureBody
        | RawKind::PreprocSplitProcedurePreamble
        | RawKind::PreprocSplitReportBraceClose
        | RawKind::PreprocSplitReportDataitemHeader
        | RawKind::PreprocSplitReportDataitemOpenOverEndif
        | RawKind::PreprocSplitTableField
        | RawKind::PreprocUndef
        | RawKind::Procedure
        | RawKind::ProcedureModifier
        | RawKind::ProfileDeclaration
        | RawKind::ProfileextensionDeclaration
        | RawKind::Property
        | RawKind::PropertyExpression
        | RawKind::PropertyName
        | RawKind::QualifiedEnumValue
        | RawKind::QueryBody
        | RawKind::QueryColumn
        | RawKind::QueryDataitem
        | RawKind::QueryDeclaration
        | RawKind::QueryFilter
        | RawKind::QuotedIdentifier
        | RawKind::RangeExpression
        | RawKind::RecordType
        | RawKind::RenderingBody
        | RawKind::RenderingLayout
        | RawKind::RenderingSection
        | RawKind::RepeatStatement
        | RawKind::RepeaterSection
        | RawKind::ReportBody
        | RawKind::ReportColumn
        | RawKind::ReportDataitem
        | RawKind::ReportDeclaration
        | RawKind::ReportextensionDeclaration
        | RawKind::RequestpageSection
        | RawKind::SchemaBody
        | RawKind::SchemaSection
        | RawKind::SeparatorAction
        | RawKind::SignedIntegerList
        | RawKind::SimpleTableRelation
        | RawKind::SortingValue
        | RawKind::SourceFile
        | RawKind::StatementBlock
        | RawKind::StringLiteral
        | RawKind::SubscriptExpression
        | RawKind::SystemactionDeclaration
        | RawKind::SystempartSection
        | RawKind::TableDeclaration
        | RawKind::TableRelationExpression
        | RawKind::TableRelationValue
        | RawKind::TabledataPermission
        | RawKind::TabledataPermissionList
        | RawKind::TableextensionDeclaration
        | RawKind::TernaryExpression
        | RawKind::TextType
        | RawKind::TimeLiteral
        | RawKind::TriggerDeclaration
        | RawKind::TypeDeclaration
        | RawKind::TypeSpecification
        | RawKind::UnaryExpression
        | RawKind::UsercontrolSection
        | RawKind::UsingStatement
        | RawKind::VarAttributeItem
        | RawKind::VarAttributeOpen
        | RawKind::VarBody
        | RawKind::VarSection
        | RawKind::VariableDeclaration
        | RawKind::VerbatimString
        | RawKind::ViewDefinition
        | RawKind::ViewsBody
        | RawKind::ViewsModBody
        | RawKind::ViewsSection
        | RawKind::WhereClause
        | RawKind::WhereCondition
        | RawKind::WhereConditions
        | RawKind::WhileStatement
        | RawKind::WithStatement
        | RawKind::XmlportAttribute
        | RawKind::XmlportBody
        | RawKind::XmlportDeclaration
        | RawKind::XmlportElement => Class::Structural,
    }
}
