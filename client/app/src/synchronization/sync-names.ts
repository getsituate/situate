// Keep the names and their order stable so they match across devices and languages.
const names = [
  "Alba",
  "Amber",
  "Aria",
  "Aster",
  "Atlas",
  "Aurora",
  "Basil",
  "Bento",
  "Birch",
  "Blue",
  "Cedar",
  "Chai",
  "Clover",
  "Coral",
  "Cosmo",
  "Dalia",
  "Dune",
  "Echo",
  "Eden",
  "Elm",
  "Ember",
  "Fern",
  "Flora",
  "Gaia",
  "Hazel",
  "Indigo",
  "Iris",
  "Jade",
  "Juno",
  "Kai",
  "Kaya",
  "Kiwi",
  "Lima",
  "Lotus",
  "Luna",
  "Mango",
  "Maple",
  "Milo",
  "Mint",
  "Mira",
  "Nori",
  "Nova",
  "Olive",
  "Onyx",
  "Opal",
  "Orion",
  "Otto",
  "Pearl",
  "Pine",
  "Poppy",
  "Rain",
  "Reed",
  "Robin",
  "Sage",
  "Sierra",
  "Sol",
  "Sora",
  "Tala",
  "Teal",
  "Terra",
  "Vega",
  "Willow",
  "Yuki",
  "Zora",
] as const;

function words(bits: number, count: number) {
  return Array.from(
    { length: count },
    (_, index) => names[(bits >>> (index * 6)) & 63],
  ).join(" ");
}

function nameBits(id: string) {
  let bits = 2166136261;
  for (const digit of id.replaceAll("-", "").toLowerCase()) {
    bits = Math.imul(bits ^ digit.charCodeAt(0), 16777619);
  }
  return bits;
}

export function pairingRequestId(bytes: readonly number[]) {
  return bytes.map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function syncName(id: string, peers: readonly string[] = []) {
  const bits = nameBits(id);
  const name = words(bits, 3);
  const matches = peers.filter(
    (peer) => peer !== id && words(nameBits(peer), 3) === name,
  );
  if (!matches.length) return name;
  const detail = words(bits >>> 18, 2);
  return `${name} · ${matches.some((peer) => words(nameBits(peer) >>> 18, 2) === detail) ? id : detail}`;
}
