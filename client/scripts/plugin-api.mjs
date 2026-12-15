import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import components from "../app/src/ai/plugin-design/components.json" with { type: "json" };
import { verifyPluginComponents } from "./plugin-components.mjs";
import {
  checkApi,
  invocationApi,
  viewApi,
} from "../app/src/plugins/public-api.ts";

const app = new URL("../app/", import.meta.url);
const source = (path) => fileURLToPath(new URL(path, app));
const config = source("tsconfig.json");
const settings = ts.readConfigFile(config, ts.sys.readFile);
const { options } = ts.parseJsonConfigFileContent(
  settings.config,
  ts.sys,
  source(".") + "/",
);
const pluginTypes = "src/plugins/types.ts";
const publicApi = "src/plugins/public-api.ts";
const contracts = [
  pluginTypes,
  publicApi,
  "src/plugins/managed-connections.ts",
  "src/plugins/protocols/bytes.ts",
  "src/plugins/protocols/http.ts",
  "src/plugins/protocols/oauth.ts",
  "src/plugins/protocols/imap.ts",
  "src/plugins/protocols/pop3.ts",
  "src/plugins/protocols/outbox.ts",
  "src/plugins/protocols/mime-stream.ts",
  "src/plugins/protocols/formats.ts",
  "src/plugins/protocols/websocket.ts",
  "src/plugins/layout-actions.ts",
  "src/layout/agent-layout.ts",
  "src/layout/navigation.ts",
  "src/layout/model.ts",
  "src/layout/registry.ts",
  "src/layout/session.ts",
  "src/layout/tree.ts",
  "src/layout/actions.ts",
  "src/layout/shortcuts.ts",
  "../packages/ui/src/shortcut-hint.ts",
];
const program = ts.createProgram(
  [source(pluginTypes), source(publicApi)],
  options,
);
const checker = program.getTypeChecker();
verifyPluginComponents(
  program.getSourceFile(source("src/plugins/ui.ts")),
  components,
);
const declarations = new Map(
  contracts.flatMap((path) =>
    (program.getSourceFile(source(path))?.statements ?? [])
      .filter(
        (node) =>
          ts.isInterfaceDeclaration(node) || ts.isTypeAliasDeclaration(node),
      )
      .map((node) => [node.name.text, node]),
  ),
);

function renderMembers(type, registry, prefix, namesOnly = false) {
  const properties = type.getProperties();
  if (
    properties.length !== Object.keys(registry).length ||
    properties.some(({ name }) => !Object.hasOwn(registry, name))
  ) {
    throw new Error(`Plugin SDK descriptions do not match ${prefix}.`);
  }
  return Object.entries(registry).flatMap(([name, entry]) => {
    const path = prefix ? `${prefix}.${name}` : name;
    const property = checker.getPropertyOfType(type, name);
    const declaration = property.valueDeclaration ?? property.declarations?.[0];
    if (!declaration)
      throw new Error(`Plugin SDK declaration missing: ${path}`);
    const propertyType = checker.getTypeOfSymbolAtLocation(
      property,
      declaration,
    );
    if (typeof entry !== "string" && "members" in entry) {
      if (!entry.summary.trim())
        throw new Error(`Plugin SDK description missing: ${path}`);
      return [
        { path, group: true, text: `\n## \`${path}\`\n\n${entry.summary}\n` },
        ...renderMembers(
          checker.getNonNullableType(propertyType),
          entry.members,
          path,
          path === "host.ui" || path === "host.vue",
        ),
      ];
    }
    const summary = typeof entry === "string" ? entry : entry.summary;
    if (!summary.trim())
      throw new Error(`Plugin SDK description missing: ${path}`);
    if (namesOnly) return [{ path, text: `- \`${path}\`: ${summary}` }];
    const signature = checker
      .typeToString(propertyType, declaration, ts.TypeFormatFlags.NoTruncation)
      .replace(
        /import\("[^"]*\/packages\/localization\/src\/index"\)/g,
        'import("@situate/localization")',
      )
      .replace(/import\("[^"]*\/packages\/ui\/src\/shortcut-hint"\)\./g, "");
    if (/import\("(?:\/|[A-Za-z]:)/.test(signature))
      throw new Error(`Nonportable plugin SDK signature: ${path}`);
    return [
      {
        path,
        text: `- \`${path}\`\n\n  \`\`\`text\n  ${signature}\n  \`\`\`\n\n  ${summary}\n`,
      },
    ];
  });
}

function supportingTypes(content) {
  const included = new Set([
    "InvocationHost",
    "CheckBindings",
    "PluginUiHost",
    "PluginInvocationContext",
  ]);
  const types = [];
  const queue = [content];
  for (const next of queue) {
    for (const [name] of next.matchAll(/\b[A-Z][A-Za-z0-9_]+\b/g)) {
      const node = declarations.get(name);
      if (!node || included.has(name)) continue;
      included.add(name);
      if (ts.isInterfaceDeclaration(node)) {
        for (const member of node.members) {
          if (!member.name || !ts.isComputedPropertyName(member.name)) continue;
          const symbol = checker.getSymbolAtLocation(member.name.expression);
          const declaration = symbol?.valueDeclaration;
          if (
            declaration &&
            ts.isVariableDeclaration(declaration) &&
            declaration.type?.getText() === "unique symbol" &&
            !included.has(symbol.name)
          ) {
            included.add(symbol.name);
            types.push(`declare const ${declaration.getText()};`);
          }
        }
      }
      const definition = node.getText().replace(/^export /, "");
      types.push(definition);
      queue.push(definition);
    }
  }
  return types.length
    ? `\n## Request and result types\n\n\`\`\`text\n${types.join("\n\n")}\n\`\`\`\n`
    : "";
}

const write = process.argv[2] === "--write";
if (process.argv.length > 3 || (process.argv[2] !== undefined && !write)) {
  throw new Error("Usage: node client/scripts/plugin-api.mjs [--write]");
}
function saveReference(file, expected) {
  const path = source(`src/plugins/reference/${file}`);
  if (write) writeFileSync(path, expected);
  else if (readFileSync(path, "utf8") !== expected) {
    throw new Error(
      `Plugin SDK reference is stale (${file}). Run node client/scripts/plugin-api.mjs --write.`,
    );
  }
}

function referenceText(title, entries) {
  const content = entries
    .map(({ text }) => text)
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return `# ${title}\n\n${content}\n${supportingTypes(content)}`;
}

const index = [
  "# Plugin SDK index",
  'Read an exact method or group by passing its name as `topic` and the matching SDK as `resource` to `read_plugin_development`. For example: `{ resource: "sdk-view", topic: "host.chat.openDraft" }`. Omit `topic` to read the full SDK. Details describe availability in views, services, checks and previews.',
  'Use `agent-tools` for the native tools offered in the current chat, or `read_plugin_design` with `resource: "components"` for Vue component props, events and slots.',
];
const topics = {};
for (const [file, title, typeName, registry, prefix] of [
  ["view", "Plugin view SDK", "PluginUiHost", viewApi, "host"],
  ["service", "Plugin service SDK", "InvocationHost", invocationApi, "context"],
  ["check", "Plugin check SDK", "CheckBindings", checkApi, ""],
]) {
  const resource = `sdk-${file}`;
  const type = checker.getTypeAtLocation(declarations.get(typeName));
  const entries = renderMembers(type, registry, prefix);
  saveReference(`${file}.md`, referenceText(title, entries));
  const rows = new Map();
  for (const { path } of entries) {
    const group = path.includes(".") && path.slice(0, path.lastIndexOf("."));
    const row = rows.has(group) ? group : path;
    if (!rows.has(row)) rows.set(row, []);
    if (row !== path) rows.get(row).push(`\`${path}\``);
  }
  index.push(
    `## ${title} (\`${resource}\`)\n\n` +
      [...rows]
        .map(
          ([path, names]) =>
            `- \`${path}\`${names.length ? `: ${names.join(", ")}` : ""}`,
        )
        .join("\n"),
  );
  topics[resource] = Object.fromEntries(
    entries.map(({ path }) => [
      path,
      referenceText(
        title,
        entries.filter(
          (entry) =>
            entry.path === path ||
            entry.path.startsWith(path + ".") ||
            (entry.group && path.startsWith(entry.path + ".")),
        ),
      ),
    ]),
  );
}
saveReference("index.md", index.join("\n\n") + "\n");
saveReference("topics.json", JSON.stringify(topics, null, 2) + "\n");
