#!/usr/bin/env node
/**
 * 发布说明助手：从上一个 tag 到 HEAD 的提交记录整理一版发布说明草稿。
 *
 * 用法：
 *   node scripts/release-notes.mjs          打印提交记录并生成 release-notes/v<版本>.md（不存在时）
 *   node scripts/release-notes.mjs --print  只打印，不写文件
 *
 * 说明：最终发布文案可以直接在生成的 Markdown 里改，改成简短的人话再提交；
 * GitHub Actions 发布时会读取 release-notes/v<版本>.md 作为 Release 说明和 latest.json 的 notes。
 */
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
process.chdir(root);

const args = new Set(process.argv.slice(2));
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
const notesPath = join(root, "release-notes", `v${version}.md`);

function git(commandArgs) {
  try {
    return execFileSync("git", commandArgs, { cwd: root, encoding: "utf8" }).trim();
  } catch {
    return "";
  }
}

const previousTag = git(["describe", "--tags", "--abbrev=0", "HEAD"]);
const range = previousTag ? `${previousTag}..HEAD` : "HEAD";
const rawLog = git(["log", range, "--pretty=format:%h\t%s"]);

const groups = {
  feat: { title: "新增", items: [] },
  fix: { title: "修复", items: [] },
  other: { title: "改进", items: [] },
};

for (const line of rawLog.split("\n").filter(Boolean)) {
  const [hash, ...rest] = line.split("\t");
  const subject = rest.join("\t").trim();
  if (!subject) continue;
  const match = subject.match(/^(feat|fix|perf|refactor|style|docs|chore|test)(?:\([^)]+\))?:\s*(.+)$/i);
  let bucket = "other";
  let text = subject;
  if (match) {
    const type = match[1].toLowerCase();
    text = match[2].trim();
    if (type === "feat") bucket = "feat";
    else if (type === "fix") bucket = "fix";
  }
  if (!text || /^bump\b|^release\b|版本号/i.test(text)) continue;
  groups[bucket].items.push(`${text}（${hash}）`);
}

const lines = [];
if (previousTag) {
  lines.push(`<!-- 上一版本：${previousTag}；提交范围：${range} -->`);
}
for (const key of ["feat", "other", "fix"]) {
  const group = groups[key];
  if (group.items.length === 0) continue;
  lines.push(`## ${group.title}`, ...group.items.map((item) => `- ${item}`), "");
}
const draft = lines.join("\n").trim() + "\n";

console.log(`版本：v${version}`);
console.log(`上一标签：${previousTag || "（无）"}`);
console.log("--- 提交记录 ---");
console.log(rawLog || "（没有新提交）");
console.log("--- 生成草稿 ---");
console.log(draft);

if (!args.has("--print")) {
  if (existsSync(notesPath)) {
    console.log(`已存在发布说明，保持不变：${notesPath}`);
  } else if (draft.trim()) {
    mkdirSync(dirname(notesPath), { recursive: true });
    writeFileSync(notesPath, draft, "utf8");
    console.log(`已写入草稿：${notesPath}（请改成人话并提交）`);
  }
}