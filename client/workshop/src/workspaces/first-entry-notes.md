# First visit and workspace appearance

## Review path

Choose **Create a workspace** in the overview, or open **Welcome** (`first-entry`) in the workshop. Finishing or skipping the welcome opens **1 · Create a workspace**. **2 · Connect AI** offers provider selection and model verification as starting states. **3 · How Situate works** offers the context and plugin examples. To review the handoff directly, open **4 · About you** (`first-day-context`) and choose **Open workspace**; the description can be left blank.

The greeting fills the content viewport before the creation form appears. Skip is immediately available; reduced motion goes directly to creation without a delay. Pausing affects only decoration, never a workspace operation. Cancel before creation returns to the normal overview. Opening an existing workspace bypasses the welcome and creation; an already-created incomplete workspace restores its retained setup step.

Creation reuses the existing name, directory selection, preflight, collision and failure interactions. Color changes are scoped to the creation surface. Successful creation records the accent on the workspace fixture; cancellation discards the color preview. Opening an existing workspace uses that fixture's appearance instead. The guided setup retains the chosen accent on its step markers and primary actions. General application-wide theme rendering and theme settings are outside this study.

## Fullscreen welcome studies

The first-visit scenario (`first-entry`) uses the Astra welcome and leads directly to creation. The earlier Opus link redirects to this welcome. The animation owns the full content viewport, including its playback controls; native window chrome remains outside the composition.

During the introduction, **Animation frame** in the controls window freezes a chosen instant without completing the scene. **Replay animation** restarts from the beginning; **Reset scenario** also restores the workspace fixture. The inspector disappears when the preview reaches creation. Skip and motion controls remain in the preview because they belong to the user experience.

The studies' own `design-notes.md` files describe their scores, artwork and remaining design questions. Review complete playback and the handoff, not only isolated stills. A detailed scene is not necessarily a more welcoming one; compare immediate recognition, reading effort and the desire to skip.

## Palette

Creation uses the same six-color picker as workspace appearance settings, backed by the workshop palette:

- Violet-deep with surface text.
- Cobalt with surface text.
- Tangerine, sky, peach and lemon with ink text.

The [brand contrast reference](../../../../design/brand/docs/tokens-and-typography.md#contrast-reference) documents these pairs. Strong outlines and native radio state distinguish choices without depending on color alone. Focus has an ink boundary when it uses the selected accent. Bend's material, wordmark and illustrative colors are not recolored. These are experimental workspace appearances, not changes to canonical tokens or a complete theme system.

## Simulation boundaries

No directories, accounts or network authentication are accessed. The folder picker selects synthetic locations. The separate controls window can hold, fail or complete workspace operations and introduce a folder collision. Device authorization, recovery-key entry and selecting a synchronized workspace remain separate design questions.

Successful creation opens AI setup immediately in the simulation. Its 2700 ms visual transition keeps the same frame, wordmark and Bend instance. The right-hand content fades out from 0–250 ms while Bend stays still. The creation check then draws from 250–750 ms, without competing movement. The finished check holds from 750–1150 ms: six short rays disperse from 750–1050 ms and Bend gives a small, satisfied nod. From 1150–2350 ms, the paper garden advances to its next waypoint while Bend shifts its weight without deforming its arch. Provider selection fades in from 2350–2700 ms as Connect AI gains its accent. No operation waits for animation completion. Failed creation leaves the form and progress unchanged.

Finishing the fullscreen welcome opens the setup frame, where the progress row appears over a 1100 ms invitation. The form remains interactive. **Opening frame** and **Replay opening** inspect this entrance without creating a workspace; loading creation directly starts settled.

**Open workspace** plays a 5.8-second celebration. The garden fills the window, Bend launches paper rockets, and an unfolding note reveals the workspace. **Pause** holds playback; **Go to workspace** skips directly to the chat. Reduced motion goes straight to the chat. **Celebration frame** and **Replay celebration** are available in the controls window while the animation is playing. The [paper-garden score](setup-journey/design-notes.md) describes the animation.

After creation, **Transition frame** and **Replay transition** inspect the handoff to AI setup. The controls disappear when provider setup advances. Choose an eligible model and run the connection check to reach the explanation. Compatible endpoints accept a manual model ID.

The chat opens with **First steps in Situate**. Choosing a suggestion opens a chat draft and removes that suggestion from the list. To restore suggestions after **Don’t show again**, turn on **Settings → Appearance → Show first steps**. Only suggestions you haven’t started are shown.

Reloading the preview reconnects to the same session without repeating completed transitions. Reloading the controls or resetting the scenario reloads the starting state.

[REQ-0045](../../../../requirements/data/requirements/REQ-0045-create-local-workspaces.md) requires AI connection before guided onboarding, with no initial manual-use bypass. The guided route models that access gate; older standalone optional-access scenes are not the onboarding contract. Production must retain answers, drafts, decisions and the current step across exit/crash and workspace transfer, require destination-device access where missing, and wait for user interaction before continuing interrupted AI work. Those durable behaviors are not implemented by this controls-session simulation. Established workspaces do not acquire a permanent AI-availability gate. Initial onboarding delivery targets macOS; post-setup tutorials are outside its scope.

## Evaluation

Can a person explain what belongs to a workspace and choose between creating, opening and synchronization? Can they locate the proposed folder, change the workspace accent, and distinguish a preview from a created workspace? Compare the animated entry with reduced motion without making users wait through either to begin.

Browser walkthroughs cover Chromium and WebKit, desktop and narrow viewports, immediate skip, color contrast pairs, validation failure/recovery, cancellation and reset. Mobile safe areas and keyboard occlusion are workshop assumptions, not native-device or assistive-technology verification.

The motion and focus treatment draws on UI Skills **Animate** (`pbakaus/animate`) and **Fixing accessibility** (`ibelick/fixing-accessibility`), subordinate to the brand's finite-welcome and motion-preference guidance. Step transitions use the workshop's canonical `rest-welcome.svg` snapshot and performance rig; the host owns the shared clock, and the paper-garden score supplies complete rigid-body poses.
