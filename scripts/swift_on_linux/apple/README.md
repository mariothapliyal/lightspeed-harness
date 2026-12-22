# Stand-ins for Apple's UI modules

`bash scripts/check_swift.sh` checks the types of the Mac app's screens (`macos/App/`) and of the app's own test (`macos/HarnessAppTest.swift`) on Linux. SwiftUI, AppKit, Charts, WebKit, LocalAuthentication and Security exist only on a Mac, so the files here declare the part of each that the app uses. They hold no behaviour: nothing here is ever run, and none of it is in the app.

A module is one file (`AppKit.swift`) or a folder of files (`SwiftUI/`). The four modules that the client's smoke test really runs against are one level up; the `Screens.swift` files here add what only the screens use of them.

## What a pass proves

The app's own code agrees with itself, as the compiler reads it:

- every call to the app's own views, models and store has the right labels, order and types;
- every switch covers its cases, every optional is unwrapped, and no name is used that was removed;
- code that is not on the main actor does not touch what is, and nothing races or is read before it is set;
- the same for the app's test, which only a Mac runs.

It finds what a merge breaks: two branches that each compile, and together do not.

## What it does not prove

Only the Mac app workflow, which builds with Apple's SDK, proves the rest:

- **That Apple's side is as declared here.** A stand-in is written from Apple's documentation, by hand. One that is too loose lets a wrong call through.
- **macOS versions.** The app runs on macOS 13. Linux does not check `if #available`, so a stand-in for something newer would hide that it is missing there.
- **Optional delegate methods.** Linux cannot declare them, so a misspelt `webView(_:didFail...)` or `windowShouldClose` is not noticed.
- **Styles, main-actor closures and views' own types** are simpler here than Apple's: a named style is a plain value, and an action is a plain closure.
- **Anything about how it looks or behaves.** Open the screen on a Mac ([add a Mac screen](../../../docs/recipes/add-a-mac-screen.md)).

## When the check says that something is missing

An error about one of Apple's names, such as "value of type 'some View' has no member 'blur'", means that the app now uses something that has no stand-in. Add it, and commit it with the change that needs it:

1. Open its page in Apple's documentation and check that it is there on **macOS 13**. If it is newer, the app must ask with `if #available` and do without it before that; say so in a comment on the stand-in, as `SettingsLink` does.
2. Copy the declaration, with its labels, defaults and overloads. Leave out what the app does not use: a gap is reported, a wrong guess is not.
3. Give it the emptiest body that compiles. A modifier gives `some View` and returns `StandIn()`; a view that SwiftUI draws is `Primitive`.
4. Put an overload for a plain `String` beside the one for `LocalizedStringKey`, marked `@_disfavoredOverload`, when Apple has both.

A new module needs its file here and its name in the list in `scripts/check_swift.sh`, after the modules it imports. Never edit the app only to please this check: the difference between Linux and a Mac belongs in these files.
