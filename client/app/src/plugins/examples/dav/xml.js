const dav = "DAV:";
const cal = "urn:ietf:params:xml:ns:caldav";
const card = "urn:ietf:params:xml:ns:carddav";

const element = (namespace, name, children = []) => ({
  namespace,
  name,
  children,
});
const prop = (...children) => element(dav, "prop", children);
const etag = () => element(dav, "getetag");

export function listing() {
  return element(dav, "propfind", [
    prop(etag(), element(dav, "displayname"), element(dav, "resourcetype")),
  ]);
}

function component(value, children) {
  return {
    ...element(cal, "comp-filter", children),
    attributes: [{ name: "name", value }],
  };
}

export function events() {
  return element(cal, "calendar-query", [
    prop(etag()),
    element(cal, "filter", [component("VCALENDAR", [component("VEVENT")])]),
  ]);
}

export function contacts({ name }) {
  if (typeof name !== "string" || !name.trim())
    throw new TypeError("Expected a contact name");
  return element(card, "addressbook-query", [
    prop(etag()),
    element(card, "filter", [
      {
        ...element(card, "prop-filter", [element(card, "text-match", [name])]),
        attributes: [{ name: "name", value: "FN" }],
      },
    ]),
  ]);
}

function matches(node, name) {
  return node.namespace === dav && node.name === name;
}

function all(node, name) {
  return node.children?.filter((child) => matches(child, name)) ?? [];
}

function content(node) {
  return (
    node.children?.filter((child) => typeof child === "string").join("") ?? ""
  );
}

function status(node) {
  const match = /^HTTP\/\d+(?:\.\d+)? +([1-5]\d\d)(?: |$)/.exec(
    content(node).trim(),
  );
  if (!match) throw new Error("Invalid DAV status");
  return Number(match[1]);
}

function resource(response, resolve) {
  const [href] = all(response, "href");
  const url = href && resolve(content(href));
  if (!url) return { error: "invalid-href" };
  const [direct] = all(response, "status");
  if (direct) return { url, status: status(direct) };

  const result = { url, propertyErrors: [] };
  const groups = all(response, "propstat");
  if (!groups.length) throw new Error("Missing DAV status");
  for (const group of groups) {
    const code = status(all(group, "status")[0]);
    const [properties] = all(group, "prop");
    if (code !== 200) {
      result.propertyErrors.push({
        status: code,
        properties: (properties.children ?? [])
          .filter((p) => p.namespace === dav)
          .map((p) => p.name),
      });
      continue;
    }
    result.status = code;
    const [tag] = all(properties, "getetag");
    const [name] = all(properties, "displayname");
    const [type] = all(properties, "resourcetype");
    if (tag) result.etag = content(tag).trim();
    if (name) result.name = content(name);
    if (type) result.collection = all(type, "collection").length > 0;
  }
  result.status ??= result.propertyErrors[0].status;
  return result;
}

export function resources(root, resolve) {
  if (!matches(root, "multistatus"))
    throw new Error("Expected DAV multistatus");
  return all(root, "response").map((response) => {
    try {
      return resource(response, resolve);
    } catch {
      return { error: "invalid-response" };
    }
  });
}
