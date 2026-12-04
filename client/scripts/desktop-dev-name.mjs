import { spawnSync } from "node:child_process";
import { pipelineGitPath } from "../../tools/pipeline-environment.mjs";

export function desktopDevProductName(root) {
  const branch = spawnSync(pipelineGitPath(), ["branch", "--show-current"], {
    cwd: root,
    encoding: "utf8",
  });
  const name = branch.status === 0 ? branch.stdout.trim() : "";
  return `Situate - ${name.replace(/[/\\:*?"<>|]/g, "-") || "dev"}`;
}
