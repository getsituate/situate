export function routine({ vue }) {
  const { h, ref, nextTick } = vue;
  return {
    props: ["model", "busy", "save", "go", "selection", "reload", "updated"],
    setup(props) {
      const draft = ref(null);
      const editButton = ref(null);
      const firstInput = ref(null);
      const saved = ref(false);
      async function edit() {
        const { minFocus, buffer } = props.model.state;
        draft.value = {
          minFocus,
          buffer,
          prioritizeReviews: props.model.state.prioritizeReviews !== false,
        };
        saved.value = false;
        await nextTick();
        firstInput.value?.select();
      }
      async function close() {
        draft.value = null;
        await nextTick();
        editButton.value?.focus();
      }
      async function submit(event) {
        event.preventDefault();
        if (props.busy) return;
        const { minFocus, buffer } = draft.value;
        if (
          await props.save({
            minFocus: Number(minFocus),
            buffer: Number(buffer),
            prioritizeReviews: draft.value.prioritizeReviews,
          })
        ) {
          saved.value = true;
          await close();
        }
      }
      function priority() {
        const choices = ["sprint work", "a review if someone’s waiting"];
        if (!draft.value)
          return choices[Number(props.model.state.prioritizeReviews !== false)];
        return h(
          "select",
          {
            "aria-label": "First priority",
            value: Number(draft.value.prioritizeReviews),
            disabled: props.busy,
            onChange: (event) => {
              draft.value.prioritizeReviews = event.target.value === "1";
            },
          },
          choices.map((label, index) => h("option", { value: index }, label)),
        );
      }
      function amount(key, label, min, max) {
        return draft.value
          ? h("input", {
              ref: key === "minFocus" ? firstInput : null,
              type: "number",
              min,
              max,
              required: true,
              "aria-label": label,
              value: draft.value[key],
              disabled: props.busy,
              onInput: (event) => {
                draft.value[key] = event.target.value;
              },
            })
          : h("strong", String(props.model.state[key]));
      }
      return () =>
        h("section", { class: "er-routine er-stack er-panel" }, [
          h("h2", { class: "er-title" }, "My morning routine"),
          h("form", { onSubmit: submit, class: "er-stack" }, [
            h("p", [
              "Start with ",
              priority(),
              ". Reserve long stretches for sprint work. Only start a ticket when I have at least ",
              amount("minFocus", "Minimum focus time in minutes", 1, 300),
              " minutes free. Leave ",
              amount("buffer", "Percentage of free time to keep open", 0, 100),
              "% of my free time unplanned.",
            ]),
            h(
              "div",
              { class: "er-buttons" },
              draft.value
                ? [
                    h(
                      "button",
                      {
                        type: "submit",
                        class: "er-action",
                        disabled: props.busy,
                      },
                      "Save routine",
                    ),
                    h(
                      "button",
                      {
                        type: "button",
                        class: "er-link",
                        disabled: props.busy,
                        onClick: close,
                      },
                      "Cancel",
                    ),
                  ]
                : [
                    h(
                      "button",
                      {
                        key: "edit",
                        ref: editButton,
                        type: "button",
                        class: "er-secondary",
                        onClick: edit,
                      },
                      "Edit routine",
                    ),
                    saved.value &&
                      h(
                        "span",
                        { role: "status", class: "er-meta" },
                        "Plan updated",
                      ),
                    h(
                      "button",
                      {
                        type: "button",
                        class: "er-link",
                        onClick: () => props.go("today"),
                      },
                      "See today’s plan",
                    ),
                  ],
            ),
          ]),
          h("details", [
            h("summary", "Morning sources"),
            h(
              "p",
              "GitHub, Jira, Slack, Work Email, Work Calendar, the Engineering Handbook and my notes.",
            ),
            h("div", { class: "er-buttons" }, [
              h(
                "button",
                {
                  type: "button",
                  class: "er-link",
                  disabled: props.busy,
                  onClick: props.reload,
                },
                "Refresh board",
              ),
              props.updated &&
                h("span", { role: "status", class: "er-meta" }, "Up to date"),
            ]),
          ]),
        ]);
    },
  };
}
