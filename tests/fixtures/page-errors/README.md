# page-errors fixture

One routine whose error starts in page code (ENG-322): `Pe Target::Check` is called by a page's
`OnOpenPage`, a field's `OnValidate` and `OnClosePage`; `Pe Opener::OpenIt` opens the page with
`RunModal`, with no trap around it. Asked for the public golden
`tests/cli-b-goldens/prove/page-errors.callers-intercept-errors.*`: the answer is `unknown`,
because an app that is not loaded may open the page inside a trap. The field's `OnValidate` is no
reason any more (ENG-1097): its error reaches the user.

Ids 53100-53199. Nothing here is compiled. The app sits in `ws/` (no root `app.json`), so
`ids_parent_baseline` does not enumerate it.
