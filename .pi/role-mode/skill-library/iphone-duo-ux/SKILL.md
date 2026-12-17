---
name: iphone-duo-ux
description: Design or review iPhone Duo experiences. Use for continuity across folding and unfolding, vertical bars, reserved regions, Split View multitasking, and UX checks before an iOS release.
---

# iPhone Duo UX

Start with a task someone can interrupt halfway through. Ask **what should the person see and be able to do next if they fold the phone right now?** Use the same task and data throughout. Two screenshots from separate launches cannot answer this question.

## Define what must survive

Name the active item, the user's place within it, any unfinished input, the next action and where Back should lead. Include pending work and recovery from errors when relevant. Treat a change in available space as a layout change, not a navigation command.

For example, open a search result, scroll to a passage and start a reply. Unfold: the results can appear beside the passage with the same result selected. Fold again: keep the passage and reply in front, with the insertion point visible. Back should still lead to the filtered results at the previous position. Opening the phone must neither send the reply nor replace it with a new draft.

## Choose what the extra space buys

The outer display is shorter and wider than a conventional iPhone. The inner display can show more context, but another app can take half of it. Use the current window's available width **and height**, size classes, margins and safe areas. Device name, orientation, launch dimensions and hinge angle alone cannot tell you what fits.

- **One continuous activity:** Keep a reader's place, a canvas's focal point or a video's subject in view. Limit line length or adjust the crop before adding panels. Leave the center usable when the screen is flat.
- **A hierarchy:** If people repeatedly go back to choose another item, show the list beside the detail when space permits. A navigation split view can collapse to the active level. Do not select the first item just to fill space.
- **Two related surfaces:** For a preview and its controls, consider a split or overlay arrangement. Keep navigation outside the arrangement. Use the same actions and hierarchy in every pose; no essential step should require unfolding or propping up the phone.

See Apple's [Human Interface Guidelines](https://developer.apple.com/design/human-interface-guidelines/designing-for-iphone-duo) and [Design for iPhone Duo](https://developer.apple.com/videos/play/tech-talks/111466/).

## Check where the controls go

In the optimized system layout, navigation, toolbars and tabs share a vertical strip on the outer display and in inner landscape. Inner portrait normally uses horizontal bars. In landscape Split View, each app's strip follows its **outside** edge. Switching sides can move the strip; switching to a right-to-left language alone does not. Align interactive content to the safe area, not the physical screen center. Backgrounds can extend farther.

1. Keep Back or Close at the top, then prominent actions such as Done. Preserve familiar groups. Keep pane-specific actions with their pane: filtering a list should not look like editing the selected item.
2. Decide what stays visible when space runs out. In a browsing flow, preserve destinations. During a task, preserve its frequent actions and important status indicators. Check where less frequent actions go when a Live Activity expands. Use one system overflow menu, with meaningful titles for symbol buttons.
3. Prefer bars managed by system navigation containers. Wide text controls can stay horizontal. Check sheets separately from their presenting view. For custom bars or web content, verify placement and overflow directly; native adaptation does not establish how custom controls behave.

See [Raise the bar with iPhone Duo](https://developer.apple.com/videos/play/tech-talks/111462/).

## Adapt to the fold without losing context

Distinguish edge insets from **reserved regions** inside the display. The outer camera is always present, the inner camera takes space when active, and the folding region matters when partially open. Prefer system containers that adapt automatically. For custom elements, use the regions the system reports instead of drawing a permanent gap down the middle.

- **Held like a book:** Keep taps and critical details off the bend. Adjust column margins or use an even grid when it keeps tiles intact. Move a menu with its source. Avoid moving a whole scrolling document to one side to solve a problem with one floating button.
- **Seated on a table, inner portrait:** A preview can stay visible above the fold while controls sit on the stable lower surface. Check that the keyboard still leaves the active field and a way to finish or cancel within reach.
- **Standing like a tent, outer display facing out:** For a hands-free task, check what someone can read at a distance and what another person might see. Do not assume both displays show the app or expose private content on a second surface by default.

See [Pose iPhone Duo](https://support.apple.com/guide/iphone/pose-iphone-duo-iphv3p93k1bm/ios), [adaptive layouts](https://developer.apple.com/videos/play/tech-talks/111463/) and [multiple displays and scenes](https://developer.apple.com/videos/play/tech-talks/111464/).

## Exercise transitions in a running session

Choose the rows relevant to the task. Test in both directions, including a reversal before the layout settles. Record any untested transition.

| Transition                                                              | What to observe                                                                                                                                                                                                                                        |
| ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Closed → open → closed while editing                                    | Same item, draft, selection and reading anchor. The next keystroke goes where expected. No duplicate action or extra Back step.                                                                                                                        |
| Flat → partly folded → flat with a menu, sheet or error open            | The source remains identifiable. All choices remain reachable. Dismissing returns focus to the right place.                                                                                                                                            |
| Inner landscape ↔ portrait with the keyboard visible                    | Controls remain recognizable as bars change axis. The field, validation and exit action can be reached without dismissing the task.                                                                                                                    |
| Full screen → landscape Split View → swap sides → full screen           | Each app gets half the display. Check both edges, the compact navigation path and restoration of the selected detail. If multiple windows are supported, try two different items in separate windows and check that drafts and focus stay independent. |
| Inner portrait → dock Picture in Picture above the app → partially fold | The app loses height. Scroll to the last item and complete the task without a hidden action or trapped scroll area.                                                                                                                                    |
| Start or stop the camera, expand or collapse a Live Activity            | Only affected elements move. Controls stay visible or discoverable in overflow, and an in-progress action keeps its target.                                                                                                                            |

Repeat the riskiest transition with large Dynamic Type, long translated labels, right-to-left content and VoiceOver. Check reading order, focus after collapse, spoken action names and whether an alternative to a difficult gesture remains available. Check one-handed reach and the stability of tabletop taps on hardware.

See [Preparing your app for iPhone Duo](https://developer.apple.com/documentation/technologyoverviews/preparing-your-app-for-iphone-duo) and [Open two apps in Split View](https://support.apple.com/guide/iphone/open-two-apps-in-split-view-on-iphone-duo-iphrj13y9uxz/ios). System multitasking and a list/detail split inside one app are separate behaviors.

## Report what the evidence supports

For each finding, give the task, starting state, transition, expected and observed result, consequence and smallest useful change. Prioritize lost work, unintended actions and blocked completion over inefficient use of space. Label predictions as risks, not reproduced defects.

Record the build SDK separately from the OS version and minimum deployment target. Apple's [preparation guide](https://developer.apple.com/iphone-duo/prepare/) distinguishes builds made with the iOS 26 SDK or earlier (compatibility layout), 27 (dynamic resizing with space reserved for the status bar) and 27.1 or later (full display and adaptive system bars). Check the current guide before release. A resizable preview tests geometry; the Duo simulator tests system transitions. Neither establishes physical reach, comfort or legibility across the bend.

For App Store questions, distinguish the product-page badge associated with Duo screenshots from editorial selection. Apple invites developers to describe support for all poses in a featuring nomination. Its [featuring criteria](https://developer.apple.com/app-store/getting-featured/) do not promise priority for new Duo apps. Describe only behavior that was verified.
