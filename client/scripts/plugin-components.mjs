import { readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { NodeTypes } from "@vue/compiler-dom";
import { compileScript, parse } from "@vue/compiler-sfc";
import ts from "typescript";

function declaredKeys(expression, filename, section) {
  if (!expression) return [];
  if (ts.isObjectLiteralExpression(expression)) {
    if (
      expression.properties.every(
        ({ name }) =>
          name && (ts.isIdentifier(name) || ts.isStringLiteral(name)),
      )
    ) {
      return expression.properties.map(({ name }) => name.text);
    }
  } else if (
    ts.isArrayLiteralExpression(expression) &&
    expression.elements.every(ts.isStringLiteral)
  ) {
    return expression.elements.map(({ text }) => text);
  } else if (ts.isCallExpression(expression)) {
    const name = expression.expression.getText();
    if (name === "_mergeDefaults")
      return declaredKeys(expression.arguments[0], filename, section);
    if (name === "_mergeModels") {
      return expression.arguments.flatMap((arg) =>
        declaredKeys(arg, filename, section),
      );
    }
  }
  throw new Error(`${filename}: cannot enumerate Vue ${section}.`);
}

function slotNames(template, filename) {
  const names = new Set();
  function visit(node) {
    if (node.type === NodeTypes.ELEMENT && node.tag === "slot") {
      const name = node.props.find(
        (prop) => prop.type === NodeTypes.ATTRIBUTE && prop.name === "name",
      );
      if (
        node.props.some(
          (prop) =>
            prop.type === NodeTypes.DIRECTIVE &&
            prop.name === "bind" &&
            (!prop.arg?.isStatic || prop.arg.content === "name"),
        )
      ) {
        throw new Error(
          `${filename}: plugin component slot names must be statically enumerable.`,
        );
      }
      names.add(name?.value?.content ?? "default");
    }
    if (node.type === NodeTypes.ROOT || node.type === NodeTypes.ELEMENT) {
      node.children.forEach(visit);
    }
  }
  visit(template);
  return [...names];
}

export function componentContract(filename, source) {
  const { descriptor, errors } = parse(source, { filename });
  if (errors.length) throw new Error(`${filename}: ${errors.join("; ")}`);
  if (!descriptor.template?.ast)
    throw new Error(`${filename}: expected a Vue template.`);
  const slots = slotNames(descriptor.template.ast, filename);
  if (!descriptor.script && !descriptor.scriptSetup)
    return { props: [], events: [], slots };
  const { content } = compileScript(descriptor, {
    id: "plugin-component",
    fs: ts.sys,
  });
  const script = ts.createSourceFile(
    filename + ".ts",
    content,
    ts.ScriptTarget.Latest,
    true,
  );
  const exported = script.statements.find(ts.isExportAssignment)?.expression;
  const options =
    exported &&
    (ts.isCallExpression(exported) ? exported.arguments[0] : exported);
  if (!options || !ts.isObjectLiteralExpression(options)) {
    throw new Error(`${filename}: expected static Vue component options.`);
  }
  const keys = (section) =>
    declaredKeys(
      options.properties.find(
        (member) =>
          ts.isPropertyAssignment(member) && member.name.text === section,
      )?.initializer,
      filename,
      section,
    );
  return { props: keys("props"), events: keys("emits"), slots };
}

export function componentReferenceIssues(name, contract, reference) {
  return Object.entries(contract).flatMap(([section, names]) => {
    const entries = reference[section] ?? {};
    const expected = new Set(names);
    return [
      ...[...expected]
        .filter(
          (key) => typeof entries[key] !== "string" || !entries[key].trim(),
        )
        .map((key) => `${name} ${section}: missing description for ${key}`),
      ...Object.keys(entries)
        .filter((key) => !expected.has(key))
        .map((key) => `${name} ${section}: undeclared ${key}`),
    ];
  });
}

export function verifyPluginComponents(module, reference) {
  const imports = new Map(
    module.statements
      .filter(ts.isImportDeclaration)
      .map(({ importClause, moduleSpecifier }) => [
        importClause?.name?.text,
        moduleSpecifier.text,
      ]),
  );
  const issues = Object.entries(reference).flatMap(([name, entry]) => {
    const specifier = imports.get(name);
    if (!specifier) throw new Error(`Missing plugin component import: ${name}`);
    const filename = fileURLToPath(
      specifier.startsWith(".")
        ? new URL(specifier, pathToFileURL(module.fileName))
        : import.meta.resolve(specifier),
    );
    return componentReferenceIssues(
      name,
      componentContract(filename, readFileSync(filename, "utf8")),
      entry,
    );
  });
  if (issues.length) throw new Error(issues.join("\n"));
}
