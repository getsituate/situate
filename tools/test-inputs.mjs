import { isImageInput } from "./ci-image.mjs";
import { windowsNativeSuites } from "./test-scope.mjs";

const shared =
  /^(package(?:-lock)?\.json|\.node-version|\.prettier[^/]*|prettier\.config\.[^/]+|eslint\.config\.[^/]+|\.editorconfig|\.gitignore)$/;
const clientConfig =
  /^client\/(package(?:-lock)?\.json|Cargo\.(toml|lock)|rust-toolchain(?:\.toml)?|\.node-version)$/;
const appConfig = /^client\/app\/[^/]+$/;
const workshopConfig =
  /^client\/workshop\/[^/]+$|^client\/workshop\/src-tauri\//;
const platformInput =
  /^tools\/bootstrap-mobile|^client\/scripts\/(?:ios-|test-native-ios|native-ios-|generate-mobile-permissions)/;
const declarations = /^changes\//;
const swiftPolicy = /^\.(?:swift-format|swiftlint\.yml)$/;
const delivery =
  /^(?:tools\/(?:actions-windows-release|change-fragments|release-inputs|release-reservation|release-qualification(?:-worker)?|release-runtime(?:-authorization|-recovery)?|release-checkpoint(?:-[a-z-]+)?|qualification-runtime-envelope|github-release|pipeline(?:-plan|-state|-operations)?)|infrastructure\/releases\/(?:allocator|github|promote|recovery|checkpoint(?:-commit)?|launch-trace|windows-feed|publish-windows|qualification-(?:host|route-guardian)))(?:\.test)?\.(?:mjs|py)$/;
const migrationContracts =
  /^tools\/(?:migration-history|published-migrations)(?:\.test)?\.mjs$/;
const migrationConsumers =
  /^(?:tools\/(?:release|release-catalog|release-inputs|release-qualification)|client\/scripts\/apple-release|infrastructure\/releases\/(?:publish|transport))(?:\.test)?\.mjs$|^client\/crates\/situate-migrations\/|^releases\//;
const fixture =
  /(^|\/)(fixtures?|__fixtures__|tests?|src|data|templates|contracts|prompts)(\/|$)/;

const publishedGuide = /^client\/app\/src\/user-guide\/content\//;
const guideCompiler = "client/scripts/user-guide.mjs";
const guideVite = "client/scripts/user-guide-vite.mjs";
const guideLinks = "client/app/src/user-guide/app-links.json";
const guideAppScript = (file) => file === guideCompiler || file === guideVite;
export const guideTests = [
  "client/scripts/user-guide.test.mjs",
  "client/scripts/user-guide-vite.test.mjs",
];
export const guideBuildInput = (file) =>
  publishedGuide.test(file) ||
  file === guideCompiler ||
  /^(?:design\/brand\/guide-(?:callouts|reading)\.css|client\/packages\/localization\/src\/catalogs\/(?:en|de)\.json)$/.test(
    file,
  );

export function isPlainDocumentation(file) {
  if (guideBuildInput(file) || fixture.test(file) || file.startsWith(".pi/"))
    return false;
  return (
    /(^|\/)(docs|concepts)\/.*\.(md|mdx|adoc|rst|txt)$/.test(file) ||
    /(^|\/)(README|AGENTS|CHANGELOG|CONTRIBUTING|SECURITY|LICENSE|NOTICE)(\.(md|mdx|adoc|rst|txt))?$/.test(
      file,
    )
  );
}

const releaseInputs = (file) =>
  /^(releases\/|tools\/release[^/]*\.mjs$|client\/scripts\/release-history[^/]*\.mjs$|client\/packages\/localization\/(locales\.json$|src\/catalogs\/releases\/))/.test(
    file,
  );
const app = /^client\/app\/(src|tests)\//;
const workshop = /^client\/workshop\/(src|tests)\//;
const ui = /^client\/packages\/(ui|localization)\//;
const brand = /^design\/brand\//;
const onboarding = /^docs\/marketing\/onboarding\//;
const capabilityCatalog =
  /^docs\/(?:product-capability-catalog\/(?:[^/]+\.md|generate-reading-edition\.py)|(?:note|task-management|email)-capabilities-fact-check\.(?:md|pdf))$/;
const rust =
  /^client\/(crates|src-tauri|native|contracts)\/|^client\/app\/src-tauri\//;
const tools = /^tools\/(?!dev-tui\/)/;
const backend = (file) => file.startsWith("services/backend/");
const syncProtocol = (file) =>
  file.startsWith("services/backend/sync-protocol/");
const syncProtocolSource =
  /^services\/backend\/sync-protocol\/(?:src\/|Cargo\.toml$)/;
const syncNativeFixture =
  /^services\/backend\/sync-protocol\/tests\/vectors\/(?:log|manifest|recovery_wire|recovery_admission)_v1\.txt$/;
const emailVisual = (file) => file.startsWith("services/backend/tests/visual/");
const backendSource = (file) =>
  backend(file) &&
  !emailVisual(file) &&
  (!syncProtocol(file) || syncProtocolSource.test(file));
const backendPreflight = (file) => file.startsWith("infrastructure/backend/");
const backendRustSuites = ["backend-format", "backend-clippy", "backend-test"];
const syncRunnerInput =
  /^(?:\.github\/workflows\/verify\.yml|tools\/(?:test(?:-inputs|-scope)?|actions-adapter|pipeline-(?:plan|setup|state))\.mjs)$/;
const ciRuntime = (file) =>
  isImageInput(file) ||
  /^tools\/(?:ci-image\.(?:lock\.json|mjs)|pipeline-container(?:-entry)?\.(?:mjs|py)|pipeline-environment\.mjs)$/.test(
    file,
  );
const design =
  /^(design|website|examples\/engineering-radar|infrastructure\/website)\//;
const productionInfrastructure = /^infrastructure\/(production|releases)\//;
const catalog =
  /^requirements\/data\/(?:foundations\.md|(?:goals|requirements)\/.*\.md)$/;
const frontend = (file) => ui.test(file) || brand.test(file);
const product = (file) =>
  app.test(file) || frontend(file) || rust.test(file) || releaseInputs(file);
const productUnit = (file) =>
  file !== "client/app/src/plugins/executor-boundary.test.ts" && product(file);
const productBrowser = (file) =>
  product(file) || guideBuildInput(file) || file === guideVite;
const adminInput = (file) =>
  file.startsWith("client/admin/") ||
  /^client\/scripts\/ui-boundary\.(?:mjs|d\.mts)$/.test(file) ||
  file === "client/scripts/browser-server.mjs" ||
  file === "tools/browser-server.mjs";
const workshopInput = (file) =>
  workshop.test(file) ||
  workshopConfig.test(file) ||
  frontend(file) ||
  rust.test(file);
const nativeHarness =
  /^(tools\/native-vm[^/]*\.(mjs|py)|client\/scripts\/(test-native[^/]*|test-agent-e2e|native-vm[^/]*|native-smoke[^/]*|native-desktop-session|coordinated-native[^/]*|agent-e2e-runtime|document-source-fixtures)\.mjs)$/;
const native = (file) =>
  product(file) ||
  guideAppScript(file) ||
  syncProtocolSource.test(file) ||
  /^client\/app\//.test(file) ||
  nativeHarness.test(file) ||
  /^client\/scripts\/(?:qualification-accessibility\.mjs|qualification-ax-text\.swift|upgrade-workspace-(?:fixture|journey)\.mjs|fixtures\/upgrade-016\/workspace\.mjs)$/.test(
    file,
  );
const windowsNative = (file) =>
  !isPlainDocumentation(file) &&
  (product(file) ||
    guideAppScript(file) ||
    syncProtocolSource.test(file) ||
    /^client\/app\//.test(file) ||
    /^client\/scripts\/(?:ai-catalog|localization-check|ui-boundary)\.mjs$/.test(
      file,
    ) ||
    file === ".github/workflows/verify.yml" ||
    /^tools\/(?:test-windows-(?:arm64|cargo|sync)|windows-vm-smoke)\.ps1$/.test(
      file,
    ) ||
    /^tools\/(?:test(?:-windows[^/]*)?|test-(?:inputs|scope)|pipeline(?:-[^/]*)?|source-verification[^/]*|actions-adapter)\.(?:mjs|py)$/.test(
      file,
    ));
// Only narrow known test entry points. Shared fixtures can feed native builds.
function frontendTestSuites(file) {
  if (
    file === "client/app/src/plugins/executor-boundary.test.ts" ||
    file === "client/app/vitest.integration.config.ts"
  )
    return [
      "client-types",
      "client-executor-integration",
      ...(file.endsWith(".config.ts") ? ["runner-unit"] : []),
    ];
  if (
    /^client\/app\/src\/.+\.test\.ts$/.test(file) ||
    file === "client/app/src/test-setup.ts" ||
    file === "client/app/vitest.config.ts"
  )
    return [
      "client-types",
      "client-vue",
      "client-vue-coverage",
      ...(file.endsWith(".config.ts") ? ["runner-unit"] : []),
      ...(file.endsWith("/test-setup.ts") ? ["client-scripts-unit"] : []),
    ];
  if (
    /^client\/app\/tests\/visual\/baselines\/(desktop|mobile)\/[^/]+\.png$/.test(
      file,
    )
  )
    return ["client-visual"];
  if (file === "client/app/playwright.visual.config.ts")
    return [
      "client-types",
      "client-visual",
      "client-visual-fixture",
      "runner-unit",
    ];
  if (
    /^client\/app\/tests\/browser\/[^/]+\.spec\.ts$/.test(file) ||
    file === "client/app/playwright.config.ts"
  )
    return [
      "client-types",
      "client-scripts-unit",
      "client-browser-chromium",
      "client-browser-webkit",
      "client-browser-webkit-smoke",
      ...(file.endsWith(".spec.ts") ? ["client-visual"] : ["runner-unit"]),
      ...(rules["client-browser-msedge"](file)
        ? ["client-browser-msedge"]
        : []),
    ];
}

const nonIosInputs = [
  /^client\/app\/tests\//,
  /^client\/app\/src-tauri\/(?:windows\/|tauri\.(?:android|macos|windows)\.conf\.json$)/,
  /^client\/crates\/(?:situate-host-windows\/|situate-host-macos\/src\/external(?:\/|\.rs$)|tauri-plugin-[^/]+\/android\/)/,
];
const iosBuildInputs = [
  /^(?:package(?:-lock)?\.json|\.github\/workflows\/verify\.yml)$/,
  /^client\/scripts\/(?:agent-e2e-(?:fixture|runtime)|native-smoke-files|ai-catalog|bundle-report|ios-[^/]+|localization-check|plugin-api|release-history|ui-boundary)\.mjs$/,
  /^client\/scripts\/(?:build-ios-shell-preview\.sh|ios-shell-catalog\.py)$/,
  /^tools\/(?:ios-build-tools|verify-ios-simulator|pipeline(?:-bootstrap|-container|-plan)?|actions-adapter|compiler-cache|test(?:-inputs)?|npm-ci|run-coordinated|worktree-supervisor)\.(?:mjs|py|sh)$/,
];
export function iosSimulatorAffected(file) {
  if (
    isPlainDocumentation(file) ||
    frontendTestSuites(file) ||
    file === "client/scripts/test-native-ios.test.mjs" ||
    nonIosInputs.some((input) => input.test(file))
  )
    return false;
  return (
    app.test(file) ||
    frontend(file) ||
    rust.test(file) ||
    clientConfig.test(file) ||
    appConfig.test(file) ||
    platformInput.test(file) ||
    iosBuildInputs.some((input) => input.test(file))
  );
}

const requirements = (file) => file.startsWith("requirements/");
const pi = (file) => file.startsWith(".pi/") || tools.test(file);
const dev = (file) =>
  file.startsWith("tools/dev-tui/") ||
  file === "client/crates/situate-fixtures/src/catalog.json" ||
  file === "design/brand/tokens.json" ||
  releaseInputs(file);
const scripts = (file) =>
  /^client\//.test(file) ||
  /^tools\/native-vm[^/]*\.(mjs|py)$/.test(file) ||
  brand.test(file) ||
  /^infrastructure\/releases\//.test(file) ||
  releaseInputs(file);
const runner = (file) =>
  tools.test(file) ||
  /^(\.github\/|client\/(scripts|docker)\/)/.test(file) ||
  releaseInputs(file);
const callbackAssets = (file) =>
  /^client\/app\/src\/ai\/browser-callback\//.test(file) ||
  /^design\/brand\/(?:tokens\.css|assets\/(?:wordmark|card)\.svg|bend\/(?:performance\.js|svg\/rest-welcome\.svg))$/.test(
    file,
  );
const core = (file) =>
  rust.test(file) ||
  syncProtocolSource.test(file) ||
  syncNativeFixture.test(file) ||
  callbackAssets(file) ||
  /^client\/packages\/localization\//.test(file) ||
  /^client\/app\/src\/ai\/.*\.json$/.test(file);
const rules = {
  "runner-fast": runner,
  "quick-source": () => true,
  "runner-unit": (file) =>
    runner(file) && !delivery.test(file) && !migrationContracts.test(file),
  "runner-screenshot-review-browser": (file) =>
    file.startsWith("tools/screenshot-review/") ||
    file === "tools/review-screenshots.mjs" ||
    file === "client/package.json" ||
    file === "client/package-lock.json",
  "delivery-migrations": (file) =>
    migrationContracts.test(file) ||
    migrationConsumers.test(file) ||
    [
      "tools/test.mjs",
      "tools/test-inputs.mjs",
      "tools/test-scope.mjs",
    ].includes(file),
  "delivery-unit": (file) =>
    delivery.test(file) ||
    /^client\/scripts\/(?:windows-release|updater-signing(?:-fixture)?)\.mjs$/.test(
      file,
    ) ||
    declarations.test(file) ||
    /^releases\//.test(file) ||
    file === "tools/test.mjs" ||
    file === "tools/test-inputs.mjs" ||
    file === "tools/test-scope.mjs",
  "runner-platform": (file) => /^tools\/bootstrap-mobile/.test(file),
  "client-scripts-platform": (file) =>
    /^client\/scripts\/(?:ios-|test-native-ios|native-ios-|generate-mobile-permissions)/.test(
      file,
    ),
  "client-scripts-platform-integration": (file) =>
    /^client\/scripts\/ios-/.test(file),
  "runner-integration": runner,
  "client-scripts-unit": scripts,
  "client-scripts-integration": scripts,
  "client-vue": productUnit,
  "client-vue-coverage": productUnit,
  "client-executor-integration": (file) =>
    product(file) || guideAppScript(file),
  "client-types": product,
  "client-plugin-sdk-reference": (file) =>
    /^client\/app\/src\//.test(file) ||
    appConfig.test(file) ||
    ui.test(file) ||
    /^client\/scripts\/plugin-(?:api|components)\.mjs$/.test(file),
  "client-architecture": (file) =>
    app.test(file) || frontend(file) || file === "tools/test.mjs",
  "client-user-guide": (file) =>
    guideBuildInput(file) ||
    file === guideVite ||
    file === guideLinks ||
    file === "client/packages/localization/locales.json",
  "client-browser-chromium": productBrowser,
  "client-browser-webkit": productBrowser,
  "client-browser-webkit-smoke": productBrowser,
  "client-browser-msedge": (file) =>
    callbackAssets(file) ||
    /^client\/app\/tests\/browser\/(?:auth-callback[^/]*|test\.ts|localization-audit[^/]*)$/.test(
      file,
    ) ||
    /^client\/app\/src-tauri\/src\/(?:auth_callback|openai_oauth)\.rs$/.test(
      file,
    ) ||
    /^client\/packages\/localization\//.test(file) ||
    file === "client/app/playwright.config.ts" ||
    file === "client/scripts/browser-server.mjs" ||
    file === "tools/browser-server.mjs" ||
    file === "tools/pipeline-setup.mjs",
  "client-visual": (file) =>
    app.test(file) ||
    frontend(file) ||
    guideAppScript(file) ||
    file === "client/scripts/browser-server.mjs" ||
    file === ".github/workflows/verify.yml" ||
    /^client\/docker\//.test(file) ||
    /^tools\/(?:browser-server|ci-image(?:\.lock)?|ci-container|pipeline-container(?:-entry)?|test-inputs|visual-tests)\.(?:json|mjs|py)$/.test(
      file,
    ),
  "client-visual-fixture": productBrowser,
  "admin-vue": adminInput,
  "admin-vue-coverage": adminInput,
  "admin-types": adminInput,
  "admin-build": adminInput,
  "admin-browser": adminInput,
  "workshop-vue": workshopInput,
  "workshop-types": workshopInput,
  "workshop-chromium": workshopInput,
  "workshop-webkit": workshopInput,
  "client-migrations": (file) =>
    /^client\/crates\/situate-migrations\//.test(file),
  "client-agent-runtime": core,
  "client-core": core,
  "client-core-macos": core,
  "client-rust-coverage": core,
  "client-host": core,
  "client-workshop-host": (file) => core(file) || workshopConfig.test(file),
  "client-format": (file) => rust.test(file),
  "client-clippy": core,
  "client-host-clippy": core,
  "client-workshop-clippy": (file) => core(file) || workshopConfig.test(file),
  "workshop-format": (file) => rust.test(file) || workshopConfig.test(file),
  "client-native": native,
  "client-native-compatibility": (file) =>
    native(file) ||
    file === ".github/workflows/verify.yml" ||
    file === ".github/workflows/release-macos.yml",
  "client-dictation-recognition": (file) =>
    /^client\/app\/src-tauri\/(?:dictation\/|build\.rs$|src\/dictation\.rs$)/.test(
      file,
    ) ||
    file === ".github/workflows/verify.yml" ||
    file === ".github/workflows/release-macos.yml",
  ...Object.fromEntries(windowsNativeSuites.map((id) => [id, windowsNative])),
  "client-agent-e2e": native,
  "client-onboarding-e2e": native,
  "client-plugins-e2e": native,
  "client-dictation-swift": (file) => rust.test(file),
  "client-workspace-access-swift": (file) => rust.test(file),
  "client-docker-context": (file) =>
    /^client\/docker\//.test(file) ||
    file === "client/scripts/test-docker-context.mjs",
  ...Object.fromEntries(backendRustSuites.map((id) => [id, backendSource])),
  "sync-protocol": (file) =>
    syncProtocol(file) || file === "services/backend/rust-toolchain.toml",
  "backend-email-visual": (file) =>
    emailVisual(file) ||
    /^services\/backend\/(?:examples\/preview_emails\.rs|Cargo\.(?:toml|lock)|rust-toolchain\.toml)$/.test(
      file,
    ) ||
    /^services\/backend\/src\/(?:account\.rs$|account\/email(?:\.rs$|\/)|mail\.rs$|hosted_accounts\/smtp\.rs$)/.test(
      file,
    ) ||
    /^client\/package(?:-lock)?\.json$/.test(file),
  "backend-docker": (file) =>
    backendSource(file) || (adminInput(file) && !isClientTest(file)),
  "backend-preflight": (file) =>
    backendPreflight(file) ||
    file === ".github/workflows/deploy-backend.yml" ||
    file === "services/backend/src/catalog.sql",
  "dev-tui-unit": dev,
  "dev-tui-macos": dev,
  "dev-tui-format": (file) => file.startsWith("tools/dev-tui/"),
  "dev-tui-clippy": dev,
  "requirements-unit": requirements,
  "requirements-catalog": requirements,
  "requirements-integration": requirements,
  "requirements-build": requirements,
  "requirements-browser": requirements,
  "design-unit": (file) =>
    design.test(file) ||
    onboarding.test(file) ||
    capabilityCatalog.test(file) ||
    productionInfrastructure.test(file) ||
    file === "client/workshop/src/ai/assets/providers/LICENSE.txt",
  "design-website-unit": (file) =>
    guideBuildInput(file) ||
    brand.test(file) ||
    /^(?:website\/|infrastructure\/website\/|infrastructure\/production\/deploy(?:\.test)?\.mjs$)/.test(
      file,
    ) ||
    file === "infrastructure/production/docker/nginx.conf" ||
    file === "infrastructure/production/blue-green/state/compose.yaml" ||
    /^client\/package(?:-lock)?\.json$/.test(file),
  "design-contracts": (file) =>
    design.test(file) || requirements(file) || isPlainDocumentation(file),
  "design-website-hosting": (file) =>
    /^(website|infrastructure\/(website|production))\//.test(file),
  "design-website-browser": (file) =>
    guideBuildInput(file) ||
    (/^website\//.test(file) && !isPlainDocumentation(file)) ||
    /^design\/brand\//.test(file) ||
    file === "infrastructure/production/docker/nginx.conf" ||
    file === ".github/workflows/deploy-website.yml" ||
    /^client\/package(?:-lock)?\.json$/.test(file) ||
    file === "client/docker/ci-browsers.json",
  "design-validation-browser": (file) => design.test(file),
  "design-reference-browser": (file) => design.test(file),
  "design-mini-reference-browser": (file) => design.test(file),
  "design-bend-browser": (file) => design.test(file),
  "design-performance-browser": (file) => design.test(file),
  "design-mini-browser": (file) => design.test(file),
  "design-first-hello-browser": (file) => design.test(file),
  "design-listening-room-browser": (file) => design.test(file),
  "pi-unit": pi,
  "pi-mcp": pi,
  "pi-test-hook": pi,
  "root-format": () => true,
  "root-line-endings": () => true,
  "root-lint": (file) => /\.[cm]?[jt]sx?$|\.vue$/.test(file),
  "root-secrets": () => true,
  "root-history-secrets": () => true,
  "root-audit": () => false,
  "root-rust": (file) => rust.test(file),
  "root-kotlin": (file) => rust.test(file),
  "root-swift": (file) => rust.test(file) || swiftPolicy.test(file),
};

export function hasSuiteInputRule(suite) {
  const id = typeof suite === "string" ? suite : suite.id;
  return Object.hasOwn(rules, id);
}

export function requiresFullSelection(file) {
  return shared.test(file) || !knownInput(file);
}

function knownInput(file) {
  return (
    isPlainDocumentation(file) ||
    guideBuildInput(file) ||
    file === ".env.example" ||
    onboarding.test(file) ||
    capabilityCatalog.test(file) ||
    app.test(file) ||
    adminInput(file) ||
    workshop.test(file) ||
    workshopConfig.test(file) ||
    ui.test(file) ||
    rust.test(file) ||
    design.test(file) ||
    productionInfrastructure.test(file) ||
    releaseInputs(file) ||
    tools.test(file) ||
    backend(file) ||
    backendPreflight(file) ||
    clientConfig.test(file) ||
    appConfig.test(file) ||
    declarations.test(file) ||
    swiftPolicy.test(file) ||
    /^(tools\/dev-tui\/|requirements\/|\.pi\/|\.github\/|client\/scripts\/|client\/docker\/)/.test(
      file,
    )
  );
}

// Unknown suites and inputs retain coverage until their consumers are classified.
export function suiteAffectedFiles(suite, files) {
  const id = typeof suite === "string" ? suite : suite.id;
  if (!hasSuiteInputRule(id)) return [...files];
  const rule = rules[id];
  return files.filter((file) => {
    if (
      [
        "root-format",
        "root-line-endings",
        "root-secrets",
        "root-history-secrets",
        "quick-source",
      ].includes(id)
    )
      return true;
    if (publishedGuide.test(file))
      return (
        [
          "client-user-guide",
          "client-browser-chromium",
          "client-browser-webkit",
          "client-browser-webkit-smoke",
          "client-visual",
          "client-visual-fixture",
          "design-website-unit",
          "design-website-browser",
        ].includes(id) ||
        (id === "root-lint" && rule(file))
      );
    const owners = frontendTestSuites(file);
    if (owners)
      return owners.includes(id) || (id === "root-lint" && rule(file));
    if (
      (backendRustSuites.includes(id) ||
        id === "backend-email-visual" ||
        id === "backend-preflight" ||
        id === "sync-protocol") &&
      ciRuntime(file)
    )
      return true;
    if (
      (id === "backend-docker" ||
        id === "backend-email-visual" ||
        id === "backend-preflight" ||
        id === "sync-protocol" ||
        backendRustSuites.includes(id)) &&
      syncRunnerInput.test(file)
    )
      return true;
    if (windowsNativeSuites.includes(id))
      return (
        requiresFullSelection(file) || clientConfig.test(file) || rule(file)
      );
    if (file === ".env.example")
      return [
        "runner-unit",
        "runner-integration",
        "client-scripts-unit",
        "client-scripts-integration",
      ].includes(id);
    if (guideTests.includes(file))
      return id === "client-user-guide" || id === "root-lint";
    if (/^(?:tools|client\/scripts)\/.*\.test\.mjs$/.test(file))
      return (
        (!id.startsWith("client-") || id.startsWith("client-scripts-")) &&
        !id.startsWith("workshop-") &&
        rule(file)
      );
    if (shared.test(file)) return id !== "root-audit";
    if (
      id === "client-docker-context" &&
      /^client\/(?:admin|workshop|packages\/(?:ui|localization))\/package\.json$/.test(
        file,
      )
    )
      return true;
    if (workshopConfig.test(file))
      return (
        id.startsWith("workshop-") ||
        id.startsWith("client-workshop-") ||
        id.startsWith("client-scripts-")
      );
    if (platformInput.test(file))
      return (
        (rule(file) && !id.startsWith("client-")) ||
        (id.startsWith("client-scripts-") && rule(file))
      );
    if (clientConfig.test(file))
      return (
        id.startsWith("client-") ||
        ((id.startsWith("admin-") || id === "backend-docker") &&
          /^client\/package(?:-lock)?\.json$/.test(file)) ||
        id.startsWith("workshop-") ||
        id === "root-rust" ||
        id === "root-swift" ||
        id === "runner-unit" ||
        ([
          "design-website-browser",
          "backend-email-visual",
          "design-website-unit",
          "runner-screenshot-review-browser",
        ].includes(id) &&
          rule(file)) ||
        (id === "delivery-migrations" &&
          /^client\/(?:Cargo\.(?:toml|lock)|rust-toolchain(?:\.toml)?)$/.test(
            file,
          ))
      );
    if (appConfig.test(file))
      return id.startsWith("client-") || id === "runner-unit";
    if (/^requirements\/(package(?:-lock)?\.json|[^/]*config[^/]*)$/.test(file))
      return id.startsWith("requirements-");
    if (isPlainDocumentation(file))
      return (
        id === "design-contracts" ||
        (id === "design-unit" &&
          (brand.test(file) ||
            onboarding.test(file) ||
            capabilityCatalog.test(file)))
      );
    if (catalog.test(file))
      return [
        "requirements-unit",
        "requirements-catalog",
        "design-contracts",
      ].includes(id);
    // Lint does not consume non-JavaScript inputs, even in an unknown area.
    if (id === "root-lint") return rule(file);
    return rule(file) || !knownInput(file);
  });
}

function isClientTest(file) {
  if (/(?:^|\/)(?:tests?|__tests__|__fixtures__)(?:\/|$)/.test(file))
    return true;
  const name = file.slice(file.lastIndexOf("/") + 1);
  return (
    /\.(?:test|spec)\..+/s.test(name) ||
    /^test-setup\..+/s.test(name) ||
    /^(?:playwright|vitest)(?:\..+)?\.config\..+/s.test(name)
  );
}
const bundledBrand =
  /^design\/brand\/(?:tokens\.(?:css|json)|assets\/[^/]+\.svg|bend\/(?:svg\/[^/]+\.svg|performance\.js|mini\/mini\.js))$/;
const clientBuildScript =
  /^client\/scripts\/(?:ai-catalog|models-dev-snapshot|release-history)\.mjs$/;

// Release selection also covers verification and delivery inputs that don't change the client.
export function requiresChangelog(file) {
  if (publishedGuide.test(file) || guideAppScript(file)) return true;
  if (
    isPlainDocumentation(file) ||
    isClientTest(file) ||
    file.endsWith("/.gitignore")
  )
    return false;
  return (
    /^client\/app\//.test(file) ||
    rust.test(file) ||
    ui.test(file) ||
    clientConfig.test(file) ||
    syncProtocolSource.test(file) ||
    bundledBrand.test(file) ||
    clientBuildScript.test(file)
  );
}

export function appAffected(file) {
  if (publishedGuide.test(file) || frontendTestSuites(file)) return false;
  if (/^(?:tools|client\/scripts)\/.*\.test\.mjs$/.test(file)) return false;
  if (
    isPlainDocumentation(file) ||
    declarations.test(file) ||
    workshopConfig.test(file) ||
    workshop.test(file) ||
    platformInput.test(file)
  )
    return false;
  if (requiresFullSelection(file)) return true;
  return (
    product(file) ||
    syncProtocolSource.test(file) ||
    clientConfig.test(file) ||
    appConfig.test(file) ||
    nativeHarness.test(file) ||
    guideAppScript(file) ||
    /^client\/scripts\/(?:apple-|updater-|qualify-direct|release|bundle-report|localization|ai-catalog|models-dev-snapshot|auth-callback|native-licenses)/.test(
      file,
    ) ||
    /^infrastructure\/releases\//.test(file)
  );
}

export function suiteSelectionReasons(suite, files) {
  return suiteAffectedFiles(suite, files).map(
    (file) => `Input changed: ${file}`,
  );
}
