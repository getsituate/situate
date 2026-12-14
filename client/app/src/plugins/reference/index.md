# Plugin SDK index

Read an exact method or group by passing its name as `topic` and the matching SDK as `resource` to `read_plugin_development`. For example: `{ resource: "sdk-view", topic: "host.chat.openDraft" }`. Omit `topic` to read the full SDK. Details describe availability in views, services, checks and previews.

Use `agent-tools` for the native tools offered in the current chat, or `read_plugin_design` with `resource: "components"` for Vue component props, events and slots.

## Plugin view SDK (`sdk-view`)

- `host.ai`: `host.ai.startChat`, `host.ai.prompt`
- `host.chat`: `host.chat.openDraft`
- `host.themeApi`
- `host.themeVariables`
- `host.localization`: `host.localization.text`, `host.localization.error`
- `host.vue`: `host.vue.defineComponent`, `host.vue.h`, `host.vue.ref`, `host.vue.useId`, `host.vue.shallowRef`, `host.vue.reactive`, `host.vue.computed`, `host.vue.readonly`, `host.vue.watch`, `host.vue.watchEffect`, `host.vue.onMounted`, `host.vue.onUnmounted`, `host.vue.onBeforeUnmount`, `host.vue.nextTick`, `host.vue.compile`
- `host.ui`: `host.ui.SituateErrorDialog`, `host.ui.SituateButton`, `host.ui.SituateIconButton`, `host.ui.SituateIcon`, `host.ui.SituateInput`, `host.ui.SituateTextarea`, `host.ui.SituateCheckbox`, `host.ui.SituateRadio`, `host.ui.SituateSelect`, `host.ui.SituateSwitch`, `host.ui.SituateFilterChip`, `host.ui.SituateField`, `host.ui.SituateBadge`, `host.ui.SituateNotice`, `host.ui.SituateEmptyState`, `host.ui.SituatePanel`, `host.ui.SituateDialog`, `host.ui.SituateDialogActions`, `host.ui.SituatePopover`, `host.ui.SituateMenu`, `host.ui.SituateDisclosure`, `host.ui.SituateTooltip`, `host.ui.SituateInfoButton`, `host.ui.SituateProgress`, `host.ui.SituateScrollbars`, `host.ui.SituateResizeHandle`
- `host.navigation`: `host.navigation.open`, `host.navigation.reveal`
- `host.layout`: `host.layout.createTab`, `host.layout.switchTab`, `host.layout.splitPane`, `host.layout.focusPane`, `host.layout.openInPane`
- `host.actions`: `host.actions.shortcut`, `host.actions.run`, `host.actions.bind`
- `host.service`: `host.service.invoke`
- `host.dependencies`: `host.dependencies.invoke`, `host.dependencies.component`

## Plugin service SDK (`sdk-service`)

- `context.invocationId`
- `context.signal`
- `context.progress`
- `context.ai`: `context.ai.startChat`, `context.ai.prompt`
- `context.files`: `context.files.read`, `context.files.write`, `context.files.list`, `context.files.search`, `context.files.readMany`
- `context.config`: `context.config.read`, `context.config.write`
- `context.data`: `context.data.read`, `context.data.write`
- `context.credentials`: `context.credentials.get`, `context.credentials.set`, `context.credentials.remove`
- `context.process`: `context.process.capability`, `context.process.run`
- `context.documents`: `context.documents.fromFile`, `context.documents.fromHttp`
- `context.http`: `context.http.request`, `context.http.requestBytes`, `context.http.openDownload`, `context.http.read`, `context.http.openUpload`, `context.http.streamUpload`, `context.http.write`, `context.http.finish`, `context.http.abort`
- `context.oauth`: `context.oauth.authorize`, `context.oauth.beginDevice`, `context.oauth.finishDevice`, `context.oauth.cancelDevice`, `context.oauth.request`, `context.oauth.revoke`, `context.oauth.remove`
- `context.imap`: `context.imap.listMailboxes`, `context.imap.search`, `context.imap.searchPages`, `context.imap.streamRaw`, `context.imap.fetchMetadata`, `context.imap.fetchRaw`
- `context.mime`: `context.mime.compose`, `context.mime.parse`, `context.mime.composeStream`, `context.mime.parseStream`
- `context.smtp`: `context.smtp.send`, `context.smtp.sendStream`
- `context.xml`: `context.xml.parse`, `context.xml.stringify`
- `context.icalendar`: `context.icalendar.parse`, `context.icalendar.stringify`
- `context.vcard`: `context.vcard.parse`, `context.vcard.stringify`
- `context.websocket`: `context.websocket.open`, `context.websocket.send`, `context.websocket.receive`, `context.websocket.close`
- `context.network`: `context.network.request`, `context.network.requestBytes`, `context.network.connectTcp`, `context.network.connectTls`
- `context.dependencies`: `context.dependencies.invoke`
- `context.gmail`: `context.gmail.invoke`
- `context.preview`: `context.preview.open`, `context.preview.step`, `context.preview.close`

## Plugin check SDK (`sdk-check`)

- `plugin`: `plugin.tools`, `plugin.skills`, `plugin.skill`, `plugin.invokeTool`, `plugin.invokeExport`
- `host`
- `preview`
- `assert`: `assert.ok`, `assert.equal`
