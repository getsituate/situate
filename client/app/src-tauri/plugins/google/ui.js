const calendarPermissions = {
  availability: ["OwnAvailability", "Availability"],
  events: [
    "PublicEvents",
    "ReadOwnedEvents",
    "CreateOwnedEvents",
    "EditOwnedEvents",
    "DeleteOwnedEvents",
    "ReadEvents",
    "CreateEvents",
    "EditEvents",
    "DeleteEvents",
  ],
  appCalendars: [
    "CreateAppCalendars",
    "ReadAppCalendars",
    "EditAppCalendars",
    "DeleteAppCalendars",
    "ReadAppEvents",
    "CreateAppEvents",
    "EditAppEvents",
    "DeleteAppEvents",
  ],
  list: ["ReadList", "AddToList", "EditList", "RemoveFromList"],
  properties: [
    "ReadProperties",
    "CreateCalendars",
    "EditProperties",
    "DeleteCalendars",
    "ClearPrimary",
  ],
  sharing: ["ReadSharing", "EditSharing", "ReadSettings"],
};
const services = {
  mail: {
    name: "gmail.name",
    common: ["read", "draft"],
    groups: [
      ["gmail.group.writing", ["draft", "send"]],
      ["gmail.group.organizing", ["labels", "modify", "insert"]],
      ["gmail.group.filters", ["filtersRead", "filtersWrite"]],
      ["gmail.group.deletion", ["delete"]],
    ],
  },
  calendar: {
    name: "google.calendar",
    common: [
      "calendarOwnAvailability",
      "calendarReadOwnedEvents",
      "calendarCreateOwnedEvents",
    ],
    groups: Object.entries(calendarPermissions).map(([group, values]) => [
      `google.group.${group}`,
      values.map((value) => `calendar${value}`),
    ]),
  },
};
const serviceIds = Object.keys(services);
const permissionService = (permission) =>
  permission.startsWith("calendar") ? "calendar" : "mail";
const only = (permissions, service) =>
  permissions.filter((permission) => permissionService(permission) === service);
const permissionHelp = {
  modify: "gmail.modifyHelp",
  delete: "gmail.deleteHelp",
  calendarClearPrimary: "google.clearPrimaryHelp",
};
const permissionKey = (permission) =>
  `${permissionService(permission) === "calendar" ? "google" : "gmail"}.permission.${permission}`;
const space = (size) => `var(--situate-space-${size})`;
const stack = (gap) => ({ display: "grid", gap: space(gap), minInlineSize: 0 });
const row = {
  display: "flex",
  flexWrap: "wrap",
  alignItems: "center",
  gap: space(3),
};
const spread = { ...row, justifyContent: "space-between" };
const divider = "1px solid var(--situate-line)";
const card = {
  ...stack(3),
  padding: space(4),
  border: divider,
  borderRadius: space(4),
};
const small = {
  fontSize: "var(--situate-text-small)",
  color: "var(--situate-muted)",
};
const sectionTitle = { fontSize: "var(--situate-text-lead)", lineHeight: 1.35 };
const groupTitle = { fontWeight: 650, fontSize: "var(--situate-text-body)" };

export default ({ vue, ui, service, localization }) => {
  const { h, ref, computed, nextTick, useId, onMounted, onBeforeUnmount } = vue;
  const {
    SituateButton: Button,
    SituateCheckbox: Checkbox,
    SituateDisclosure: Disclosure,
    SituateRadio: Radio,
    SituateInfoButton: InfoButton,
    SituateDialog: Dialog,
    SituateErrorDialog: ErrorDialog,
  } = ui;
  const { text, error: message } = localization;
  const label = (key, params) => text(`google.${key}`, params);
  const serviceName = (key) => text(services[key].name);
  const displayPermissions = (permissions) =>
    permissions.includes("read")
      ? permissions.filter((permission) => permission !== "metadata")
      : permissions;
  const describe = (permissions) =>
    displayPermissions(permissions)
      .map((permission) => text(permissionKey(permission)))
      .join(" · ");
  const summarize = (permissions) => {
    const displayed = displayPermissions(permissions);
    return displayed.length <= 2
      ? describe(displayed)
      : label("permissionSummary", {
          permissions: describe(displayed.slice(0, 2)),
          count: displayed.length - 2,
        });
  };
  const button = (key, onClick, attrs = {}) =>
    h(Button, { onClick, ...attrs }, () => label(key));
  const p = (value, style, attrs = {}) =>
    h("p", { ...attrs, style: { margin: 0, ...style } }, value);

  return {
    settings: {
      id: "situate-google:accounts",
      title: () => label("name"),
      icon: "settings",
      component: vue.defineComponent({
        setup() {
          const id = useId();
          const title = ref();
          const accounts = ref();
          const loading = ref(true);
          const editor = ref();
          const selected = ref([]);
          const readAccess = computed(() =>
            selected.value.includes("read")
              ? "read"
              : selected.value.includes("metadata")
                ? "metadata"
                : "",
          );
          const requested = computed(() =>
            editor.value?.serviceKey !== "calendar" &&
            readAccess.value === "read" &&
            !selected.value.includes("metadata")
              ? [...selected.value, "metadata"]
              : selected.value,
          );
          const expanded = ref([]);
          const drafts = new Map();
          const attempt = ref();
          const busy = ref(false);
          const failure = ref();
          const confirmation = ref();
          const invalid = ref(false);
          let opener;
          const submitId = `${id}-continue`;
          const accountHeading = (accountId) => `${id}-${accountId}-identity`;
          const editorKey = (account, serviceKey) =>
            account ? `${account.id}:${serviceKey ?? "all"}` : "connect";
          const focus = async (elementId) => {
            await nextTick();
            (
              (elementId && document.getElementById(elementId)) ||
              title.value
            )?.focus();
          };
          const report = (error) => {
            if ((error?.message ?? error) !== "native.google.cancelled")
              failure.value = error;
          };
          const call = (name, args = {}) => service.invoke(name, args);
          const load = async () => {
            loading.value = true;
            try {
              accounts.value = await call("listAccounts");
            } catch (error) {
              if (!failure.value) report(error);
            } finally {
              loading.value = false;
            }
          };
          const cancel = () =>
            attempt.value
              ? call("cancelSignIn", { id: attempt.value })
              : Promise.resolve();
          onMounted(load);
          onBeforeUnmount(() => {
            void cancel().catch(() => undefined);
          });

          function openEditor(account, serviceKey, event) {
            opener = event.currentTarget.id;
            editor.value = { account, serviceKey };
            const remembered = drafts.get(editorKey(account, serviceKey));
            const confirmed = account?.permissions ?? [];
            selected.value = remembered
              ? [
                  ...confirmed.filter(
                    (permission) =>
                      serviceKey &&
                      permissionService(permission) !== serviceKey,
                  ),
                  ...remembered.permissions,
                ]
              : [...confirmed];
            expanded.value = remembered?.expanded ?? [];
            invalid.value = false;
            void focus();
          }
          function back() {
            const { account, serviceKey } = editor.value;
            drafts.set(editorKey(account, serviceKey), {
              permissions: serviceKey
                ? only(selected.value, serviceKey)
                : selected.value,
              expanded: expanded.value,
            });
            editor.value = undefined;
            void focus(opener);
          }
          function clearDrafts(account) {
            for (const serviceKey of [undefined, ...serviceIds])
              drafts.delete(editorKey(account, serviceKey));
          }
          function changePermission(permission, checked) {
            invalid.value = false;
            selected.value = checked
              ? [...selected.value, permission]
              : selected.value.filter((value) => value !== permission);
          }
          function changeReadAccess(access) {
            invalid.value = false;
            const other = selected.value.filter(
              (permission) =>
                permission !== "read" && permission !== "metadata",
            );
            selected.value = access ? [...other, access] : other;
          }
          function selectAll(keys) {
            invalid.value = false;
            const permissions = keys.flatMap((key) => [
              ...services[key].common,
              ...services[key].groups.flatMap(([, options]) => options),
            ]);
            selected.value = [...new Set([...selected.value, ...permissions])];
            expanded.value = keys;
          }
          function changes() {
            const confirmed = editor.value.account?.permissions ?? [];
            return {
              added: requested.value.filter(
                (permission) => !confirmed.includes(permission),
              ),
              removed: confirmed.filter(
                (permission) => !requested.value.includes(permission),
              ),
              retained: confirmed.filter((permission) =>
                requested.value.includes(permission),
              ),
            };
          }
          function review(event) {
            event.preventDefault();
            if (busy.value) return;
            if (!selected.value.length) {
              invalid.value = true;
              void focus(
                `${id}-${services[editor.value.serviceKey ?? "mail"].common[0]}`,
              );
              return;
            }
            const { removed } = changes();
            if (removed.length) {
              confirmation.value = {
                kind: "reduce",
                account: editor.value.account,
                removed,
              };
            } else {
              void authorize();
            }
          }
          async function authorize() {
            if (busy.value) return;
            const account = editor.value.account;
            confirmation.value = undefined;
            busy.value = true;
            attempt.value = crypto.randomUUID();
            void focus();
            let destination = submitId;
            try {
              const granted = await call("authorize", {
                id: attempt.value,
                accountId: account?.id,
                permissions: requested.value,
              });
              accounts.value = account
                ? accounts.value.map((item) =>
                    item.id === granted.id ? granted : item,
                  )
                : [...accounts.value, granted];
              clearDrafts(account);
              editor.value = undefined;
              destination = accountHeading(granted.id);
            } catch (error) {
              report(error);
              await load();
              if (account) {
                editor.value.account =
                  accounts.value?.find((item) => item.id === account.id) ??
                  account;
              }
            } finally {
              attempt.value = undefined;
              busy.value = false;
              if (!failure.value) await focus(destination);
            }
          }
          function closeConfirmation() {
            const destination =
              confirmation.value?.kind === "reduce" ? submitId : opener;
            confirmation.value = undefined;
            void focus(destination);
          }
          async function disconnect() {
            const account = confirmation.value.account;
            confirmation.value = undefined;
            busy.value = true;
            try {
              await call("disconnect", { accountId: account.id });
              clearDrafts(account);
            } catch (error) {
              report(error);
            } finally {
              await load();
              busy.value = false;
              if (!failure.value) await focus(opener);
            }
          }

          const heading = (key, params) =>
            h(
              "h1",
              { ref: title, tabindex: -1, style: { margin: 0 } },
              label(key, params),
            );
          const editId = (account, key) => `${id}-${account.id}-${key}`;
          function serviceRow(account, key) {
            const granted = only(account.permissions, key);
            const missing = only(account.missing, key);
            const summary = summarize(granted);
            const name = serviceName(key);
            return h(
              "section",
              {
                key,
                "aria-labelledby": `${editId(account, key)}-heading`,
                style: {
                  ...spread,
                  borderBlockStart: divider,
                  paddingBlockStart: space(3),
                },
              },
              [
                h("div", { style: { ...stack(1), flex: "1 1 16rem" } }, [
                  h(
                    "h3",
                    {
                      id: `${editId(account, key)}-heading`,
                      style: { ...groupTitle, margin: 0 },
                    },
                    name,
                  ),
                  p(
                    account.reconnect && summary
                      ? label("previousPermissions", { permissions: summary })
                      : summary || label("noPermissions"),
                    small,
                  ),
                  !account.reconnect && missing.length
                    ? p(
                        label("missingPermissions", {
                          permissions: describe(missing),
                        }),
                        small,
                        { role: "status" },
                      )
                    : null,
                ]),
                button("edit", (event) => openEditor(account, key, event), {
                  id: editId(account, key),
                  variant: "secondary",
                  disabled: busy.value,
                  "aria-label": label("editFor", {
                    service: name,
                    email: account.email,
                  }),
                }),
              ],
            );
          }
          function accountCard(account) {
            const name = account.email;
            return h(
              "article",
              {
                key: account.id,
                style: card,
                "aria-labelledby": accountHeading(account.id),
              },
              [
                h("div", { style: spread }, [
                  h(
                    "h2",
                    {
                      id: accountHeading(account.id),
                      tabindex: -1,
                      "data-localization-content": "identity",
                      style: { ...sectionTitle, margin: 0 },
                    },
                    name,
                  ),
                  button(
                    "disconnect",
                    (event) => {
                      opener = event.currentTarget.id;
                      confirmation.value = { kind: "disconnect", account };
                    },
                    {
                      id: editId(account, "disconnect"),
                      variant: "ghost",
                      disabled: busy.value,
                      "aria-label": label("disconnectFor", { email: name }),
                    },
                  ),
                ]),
                account.reconnect
                  ? h("div", { style: spread }, [
                      p(label("reconnectRequired"), small, { role: "status" }),
                      button(
                        "reconnect",
                        (event) => openEditor(account, undefined, event),
                        {
                          id: editId(account, "reconnect"),
                          disabled: busy.value,
                          "aria-label": label("reconnectFor", { email: name }),
                        },
                      ),
                    ])
                  : null,
                ...serviceIds.map((key) => serviceRow(account, key)),
              ],
            );
          }
          function overview() {
            if (accounts.value === undefined)
              return [
                heading("name"),
                loading.value
                  ? p(label("loading"), small, { role: "status" })
                  : failure.value
                    ? null
                    : button("retry", load, { variant: "secondary" }),
              ];
            return [
              h("div", { style: spread }, [
                heading("name"),
                button(
                  "connect",
                  (event) => openEditor(null, undefined, event),
                  { id: `${id}-connect`, disabled: busy.value },
                ),
              ]),
              accounts.value.length
                ? h(
                    "section",
                    { style: stack(3), "aria-label": label("accounts") },
                    accounts.value.map(accountCard),
                  )
                : p(label("noAccounts"), small),
            ];
          }
          function checkbox(permission, invalidPermission) {
            const key = `${id}-${permission}`;
            const reading = permission === "read";
            const limited = reading && readAccess.value === "metadata";
            const detail = reading
              ? limited
                ? "gmail.metadataHelp"
                : "google.readIncludesDetails"
              : permissionHelp[permission];
            const error = invalid.value && invalidPermission === permission;
            return h(
              "label",
              {
                key: permission,
                for: key,
                style: {
                  ...row,
                  flexWrap: "nowrap",
                  minBlockSize: "44px",
                  cursor: "pointer",
                },
              },
              [
                h(Checkbox, {
                  id: key,
                  modelValue: reading
                    ? Boolean(readAccess.value)
                    : selected.value.includes(permission),
                  "aria-labelledby": `${key}-label`,
                  "aria-invalid": error || undefined,
                  "aria-describedby":
                    [detail && `${key}-help`, error && `${id}-validation`]
                      .filter(Boolean)
                      .join(" ") || undefined,
                  "onUpdate:modelValue": (checked) =>
                    reading
                      ? changeReadAccess(checked ? "read" : "")
                      : changePermission(permission, checked),
                }),
                h("span", [
                  h(
                    "span",
                    { id: `${key}-label` },
                    limited
                      ? label("readDetailsOnly")
                      : text(permissionKey(permission)),
                  ),
                  detail
                    ? h(
                        "small",
                        {
                          id: `${key}-help`,
                          style: { ...small, display: "block" },
                        },
                        text(detail),
                      )
                    : null,
                ]),
              ],
            );
          }
          function readPicker(invalidPermission) {
            return h("div", { key: "read" }, [
              checkbox("read", invalidPermission),
              h(
                Disclosure,
                {
                  label: label("readAccessOptions"),
                  style: { ...small, paddingInlineStart: space(3) },
                },
                () =>
                  h(
                    "fieldset",
                    {
                      "aria-label": label("readAccessOptions"),
                      style: { border: 0, margin: 0, padding: 0 },
                    },
                    ["read", "metadata"].map((access) =>
                      h(
                        "label",
                        {
                          key: access,
                          style: {
                            ...row,
                            flexWrap: "nowrap",
                            minBlockSize: "44px",
                            cursor: "pointer",
                          },
                        },
                        [
                          h(Radio, {
                            name: `${id}-read-access`,
                            value: access,
                            modelValue: readAccess.value,
                            "onUpdate:modelValue": changeReadAccess,
                          }),
                          access === "read"
                            ? text(permissionKey("read"))
                            : label("readDetailsOnly"),
                        ],
                      ),
                    ),
                  ),
              ),
            ]);
          }
          function permissionPicker(key, invalidPermission) {
            const { account } = editor.value;
            const { common, groups } = services[key];
            const known = account
              ? [...account.permissions, ...account.missing]
              : [];
            const visible = [
              ...new Set([...common, ...only(known, key)]),
            ].filter((permission) => permission !== "metadata");
            const open = expanded.value.includes(key);
            const optionsId = `${id}-${key}-options`;
            const missing = only(account?.missing ?? [], key);
            const extraSelected = only(selected.value, key).filter(
              (permission) =>
                permission !== "metadata" && !visible.includes(permission),
            );
            return h(
              "section",
              { key, style: card, "aria-labelledby": `${id}-${key}-service` },
              [
                h(
                  "h2",
                  {
                    id: `${id}-${key}-service`,
                    style: { ...sectionTitle, margin: 0 },
                  },
                  serviceName(key),
                ),
                missing.length
                  ? p(
                      label("requestAgain", { permissions: describe(missing) }),
                      small,
                    )
                  : null,
                h(
                  "div",
                  visible.map((permission) =>
                    permission === "read"
                      ? readPicker(invalidPermission)
                      : checkbox(permission, invalidPermission),
                  ),
                ),
                h(
                  Button,
                  {
                    variant: "ghost",
                    style: { justifySelf: "start" },
                    "aria-expanded": open,
                    "aria-controls": optionsId,
                    onClick: () => {
                      expanded.value = open
                        ? expanded.value.filter((value) => value !== key)
                        : [...expanded.value, key];
                    },
                  },
                  () =>
                    label(open ? "fewerPermissions" : "morePermissions", {
                      service: serviceName(key),
                    }),
                ),
                !open && extraSelected.length
                  ? p(
                      label("retained", {
                        permissions: summarize(extraSelected),
                      }),
                      small,
                    )
                  : null,
                h(
                  "div",
                  { id: optionsId, hidden: !open },
                  open
                    ? groups.flatMap(([group, permissions]) => {
                        const more = permissions.filter(
                          (permission) => !visible.includes(permission),
                        );
                        return more.length
                          ? [
                              h(
                                "fieldset",
                                {
                                  key: group,
                                  style: {
                                    border: 0,
                                    borderBlockStart: divider,
                                    margin: `0 0 ${space(2)}`,
                                    padding: 0,
                                    minInlineSize: 0,
                                  },
                                },
                                [
                                  h(
                                    "legend",
                                    {
                                      style: {
                                        ...groupTitle,
                                        paddingInlineEnd: space(2),
                                      },
                                    },
                                    text(group),
                                  ),
                                  ...more.map((permission) =>
                                    checkbox(permission, invalidPermission),
                                  ),
                                ],
                              ),
                            ]
                          : [];
                      })
                    : [],
                ),
              ],
            );
          }
          function changeSummary(account) {
            if (!account) return null;
            const { added, removed, retained } = changes();
            if (!added.length && !removed.length) return null;
            return h(
              "section",
              { style: stack(2), "aria-label": label("changes") },
              [
                added.length
                  ? p(label("added", { permissions: describe(added) }), small)
                  : null,
                removed.length
                  ? p(
                      label("removed", { permissions: describe(removed) }),
                      small,
                    )
                  : null,
                retained.length
                  ? p(
                      label("retained", { permissions: summarize(retained) }),
                      small,
                    )
                  : null,
              ],
            );
          }
          function form() {
            const { account, serviceKey } = editor.value;
            if (attempt.value)
              return [
                heading("waiting"),
                p(label("browserHelp"), undefined, { role: "status" }),
                button("cancelSignIn", () => void cancel().catch(report), {
                  variant: "secondary",
                  style: { justifySelf: "start" },
                }),
              ];
            const keys = serviceKey ? [serviceKey] : serviceIds;
            return [
              h("div", { style: spread }, [
                heading(
                  serviceKey
                    ? "editService"
                    : account
                      ? "reconnect"
                      : "connect",
                  { service: serviceKey && serviceName(serviceKey) },
                ),
                button("selectAllPermissions", () => selectAll(keys), {
                  variant: "secondary",
                }),
              ]),
              account
                ? p(account.email, small, {
                    "data-localization-content": "identity",
                  })
                : null,
              account?.reconnect
                ? p(label("reconnectRequired"), small, { role: "status" })
                : null,
              h("form", { style: stack(4), onSubmit: review }, [
                invalid.value
                  ? p(
                      account
                        ? label("selectOrDisconnect")
                        : text("native.google.permissionsRequired"),
                      undefined,
                      { id: `${id}-validation`, role: "alert" },
                    )
                  : null,
                h(
                  "div",
                  {
                    style: {
                      ...stack(3),
                      alignItems: "start",
                      gridTemplateColumns:
                        keys.length === 1
                          ? undefined
                          : "repeat(auto-fit, minmax(min(100%, 17rem), 1fr))",
                    },
                  },
                  keys.map((key) =>
                    permissionPicker(key, services[keys[0]].common[0]),
                  ),
                ),
                changeSummary(account),
                h(
                  "div",
                  {
                    style: {
                      ...spread,
                      position: "sticky",
                      insetBlockEnd: 0,
                      background: "var(--situate-surface)",
                      paddingBlock: space(3),
                      borderBlockStart: divider,
                    },
                  },
                  [
                    button("back", back, { variant: "secondary" }),
                    h("div", { style: row }, [
                      h(InfoButton, {
                        label: label("consentInfo"),
                        text: label("consentHelp"),
                      }),
                      h(Button, { id: submitId, type: "submit" }, () =>
                        label("continue"),
                      ),
                    ]),
                  ],
                ),
              ]),
            ];
          }
          function confirmDialog() {
            if (!confirmation.value) return null;
            const { kind, account, removed } = confirmation.value;
            const reducing = kind === "reduce";
            const dialogTitle = `${id}-confirm-title`;
            const dialogBody = `${id}-confirm-body`;
            return h(
              Dialog,
              {
                open: true,
                onCancel: closeConfirmation,
                "aria-labelledby": dialogTitle,
                "aria-describedby": reducing
                  ? `${dialogBody} ${id}-consequences`
                  : dialogBody,
              },
              {
                header: () =>
                  h(
                    "h2",
                    { id: dialogTitle },
                    label(reducing ? "reductionTitle" : "disconnectTitle"),
                  ),
                default: () =>
                  reducing
                    ? [
                        p(
                          label("reductionHelp", { email: account.email }),
                          undefined,
                          { id: dialogBody },
                        ),
                        h(
                          "ul",
                          displayPermissions(removed).map((permission) =>
                            h(
                              "li",
                              { key: permission },
                              text(permissionKey(permission)),
                            ),
                          ),
                        ),
                        p(label("reductionConsequences"), undefined, {
                          id: `${id}-consequences`,
                        }),
                      ]
                    : p(
                        label("disconnectHelp", { email: account.email }),
                        undefined,
                        { id: dialogBody },
                      ),
                actions: () => [
                  button("cancel", closeConfirmation, {
                    variant: "secondary",
                    autofocus: true,
                  }),
                  button(
                    reducing ? "revokeAndReconnect" : "disconnect",
                    reducing ? authorize : disconnect,
                    { variant: "danger" },
                  ),
                ],
              },
            );
          }
          return () =>
            h(
              "section",
              {
                style: {
                  ...stack(4),
                  padding: space(5),
                  maxInlineSize: "48rem",
                  marginInline: "auto",
                  overflowWrap: "anywhere",
                },
              },
              [
                ...(editor.value ? form() : overview()),
                confirmDialog(),
                failure.value
                  ? h(ErrorDialog, {
                      open: true,
                      message: message(failure.value),
                      onDismiss: () => {
                        failure.value = undefined;
                        void focus(editor.value ? submitId : opener);
                      },
                    })
                  : null,
              ],
            );
        },
      }),
    },
  };
};
