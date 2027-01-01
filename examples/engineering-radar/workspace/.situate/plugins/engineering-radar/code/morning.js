import { plan } from "./today.js";

const section = (title, ...lines) => ({ title, lines });
const source = (label, text) => ({ label, text });
const slackSource = (message) =>
  source(`Slack · ${message.from} · ${message.channel}`, message.text);
const ticketSource = (ticket) =>
  source(`Jira · ${ticket.id} · ${ticket.title}`, ticket.why);

function reviewDraft(pr, decision, architecture) {
  if (
    pr.ticket === "AUTH-87" &&
    pr.diff?.includes('- router.post("/v1/sign-in"')
  ) {
    return [
      decision
        ? `Can we keep the v1 sign-in route through ${decision.deadline}, as agreed in ADR-017?`
        : "Can we confirm the cutoff date before removing the v1 sign-in route?",
      architecture?.text,
      "Removing it now would lock out anyone still using older clients.",
    ]
      .filter(Boolean)
      .join(" ");
  }
  if (pr.diff?.includes("key: newKey()") && pr.diff.includes("retryOnTimeout"))
    return "Could we create the key before defining charge and reuse it on retry? If the provider accepted the first payment but the response timed out, a new key could mean a second charge. Can we cover that case with a test?";
  if (pr.diff?.includes("onAttempt(") && pr.diff.includes("checkout.retries"))
    return "Does onAttempt also run for the initial request? A clean checkout should record zero retries. Could we add that case before we use these counts on staging?";
  return "";
}

function prepareInbox({
  github,
  jira,
  slack,
  mail,
  architecture,
  decision,
  launch,
}) {
  const question = slack.question;
  const reviews = github.map(({ number, ...pr }) => {
    const request = slack.review.text.split(/\s+/).includes(`#${number}`);
    const issue = jira.tickets.find((t) => t.id === pr.ticket);
    const migration = pr.ticket === "AUTH-87";
    return {
      ...pr,
      kind: "review",
      headline:
        pr.id === "migration"
          ? `Review ${pr.person.split(" ")[0]}’s checkout migration`
          : undefined,
      draft: reviewDraft(pr, decision, architecture),
      source: `GitHub · #${number}`,
      priority: request ? 1 : issue?.goal ? 4 : 5,
      evidence: [
        ...(request ? [slackSource(slack.review)] : []),
        ...(migration
          ? [decision, architecture, slackSource(question)].filter(Boolean)
          : []),
        ...(issue ? [ticketSource(issue)] : []),
      ],
    };
  });
  const auth = jira.tickets.find((t) => t.id === "AUTH-87");
  return [
    ...reviews,
    {
      id: "mobile",
      kind: "slack",
      priority: 2,
      minutes: 5,
      title: "Sign-in after the migration",
      person: question.from,
      source: `Slack · ${question.channel}`,
      body: question.text,
      draft: decision
        ? [
            `Hi ${question.from.split(" ")[0]}, the old sign-in endpoint will stay available through ${decision.deadline}.`,
            architecture?.text,
            auth && `You can track the rollout in ${auth.id}.`,
          ]
            .filter(Boolean)
            .join(" ")
        : "I need to confirm the cutoff date with the architecture group. I’ll check at our next sync.",
      evidence: [decision, architecture, auth && ticketSource(auth)].filter(
        Boolean,
      ),
    },
    {
      id: "examples",
      kind: "email",
      priority: 3,
      minutes: 5,
      title: mail.subject,
      person: mail.from,
      source: `Email · ${mail.time}`,
      body: mail.text,
      draft: launch
        ? `Hi ${mail.from.split(" ")[0]},\n\n${launch.text.replace("I promised Lisa", "I’ll send you")} Will that leave enough time for a trial run?\n\nAlex`
        : "I’ll check the delivery date and get back to you before the walkthrough.",
      evidence: launch ? [launch] : [],
    },
  ];
}

function maintenanceConflict(fallback, slack) {
  const outage = slack.maintenance;
  const slot = fallback?.text.match(/(\w+) at (\d\d:\d\d)/);
  return (
    slot &&
    slot[1] === outage.day &&
    slot[2] >= outage.start &&
    slot[2] < outage.end
  );
}

function spokenPlan(planned) {
  const work = planned.map(
    ({ title }) => title.charAt(0).toLowerCase() + title.slice(1),
  );
  if (!work.length)
    return "I’ll focus on meetings and follow-ups. No development task fits the time left.";
  const next =
    work.length === 1
      ? work[0]
      : work.slice(0, -1).join(", ") + " and " + work.at(-1);
  return `I’ll ${next}.`;
}

export function morning(input, state) {
  const {
    jira,
    slack,
    calendar,
    architecture,
    decision,
    fallback,
    manager,
    followUp,
  } = input;
  const items = prepareInbox(input);
  const response = state.decisions.migration?.status;
  const confirmation = slack.access?.granted === true ? slack.access : null;
  const access = Boolean(confirmation || state.access);
  const risk = !access && maintenanceConflict(fallback, slack);
  const tickets = jira.tickets.map((ticket) => {
    if (ticket.id !== "PAY-151") return ticket;
    return access
      ? { ...ticket, why: confirmation?.text ?? ticket.why }
      : {
          ...ticket,
          title: `${ticket.title} if I get access`,
          why: "Confirm staging access with Nora at standup before starting this test.",
        };
  });
  const goals = tickets.filter((ticket) => ticket.goal);
  const alerts = risk
    ? [
        {
          id: "staging",
          title: "Staging access pending",
          target: "daily",
        },
      ]
    : [];
  const blocker = access
    ? confirmation
      ? `${confirmation.from.split(" ")[0]} confirmed my staging access.`
      : "I’ve confirmed my staging access for the retry test."
    : risk
      ? "I need staging access from Nora today. Our backup slot conflicts with maintenance."
      : "I need to confirm staging access with Nora before running the tests.";
  const schedule = plan({ items, tickets, meetings: calendar, state });
  const planned = schedule.blocks
    .filter((block) => block.type === "focus")
    .map((block) => block.entry);
  const briefings = {
    daily: {
      sections: [
        section("Yesterday", jira.yesterday),
        section(
          "Today",
          [
            response === "sent" ? "I’ve sent Sarah my review." : "",
            spokenPlan(planned),
          ]
            .filter(Boolean)
            .join(" "),
        ),
        {
          ...section(access ? "Access confirmed" : "Blocker", blocker),
          staging: true,
        },
      ],
      evidence: [
        source("Jira · Sprint goal", jira.goal),
        ...(confirmation
          ? [slackSource(confirmation)]
          : risk
            ? [fallback, slackSource(slack.maintenance)]
            : []),
        ...goals.map(ticketSource),
      ],
    },
    architecture: {
      sections: [
        section(
          "Last agreement",
          decision?.text || "I need to confirm the cutoff date.",
          ...(architecture ? [architecture.text] : []),
        ),
        section("Open question", slack.question.text),
        section(
          "Decision needed",
          "What share of clients still uses v1? Decide what to do if they need more time.",
        ),
      ],
      evidence: [decision, architecture, slackSource(slack.question)],
    },
    refinement: {
      sections: [
        section("Sprint goal", jira.goal),
        section("Still open", ...goals.map((t) => t.title)),
        section(
          "Propose",
          "Force a timeout after the first charge succeeds. Check that the retry doesn’t charge the customer again.",
        ),
      ],
      evidence: [
        ...goals.map(ticketSource),
        confirmation
          ? slackSource(confirmation)
          : slackSource(slack.maintenance),
      ],
    },
    "one-on-one": {
      sections: [
        section("Progress", jira.yesterday),
        section("From last time", manager?.text || "No previous 1:1 note."),
        section(
          "Ask Jordan",
          followUp?.text || "What would you like to discuss?",
        ),
      ],
      evidence: [manager, followUp, source("Jira · Monday", jira.yesterday)],
    },
  };
  const meetings = calendar.map((entry) => {
    const brief = briefings[entry.id] || {
      sections: [section("Agenda", entry.agenda)],
      evidence: [],
    };
    return {
      ...entry,
      sections: brief.sections,
      evidence: [
        source("Calendar", entry.agenda),
        ...brief.evidence.filter(Boolean),
      ],
    };
  });
  return {
    accessFromSlack: Boolean(confirmation),
    day: "Tuesday, June 16",
    tickets,
    meetings,
    items,
    alerts,
    state,
  };
}
