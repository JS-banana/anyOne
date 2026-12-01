#!/usr/bin/env node
import { readFileSync } from 'node:fs';

const msgPath = process.argv[2];
if (!msgPath) {
  console.error('✖ Missing commit message file path.');
  process.exit(1);
}

const raw = readFileSync(msgPath, 'utf8');
const header =
  raw
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line.length > 0 && !line.startsWith('#')) ?? '';

if (/^(Merge |Revert "|fixup! |squash! )/.test(header)) {
  process.exit(0);
}

const ALLOWED_TYPES = [
  'feat',
  'fix',
  'docs',
  'style',
  'refactor',
  'perf',
  'test',
  'build',
  'ci',
  'chore',
  'revert',
];

const pattern = new RegExp(`^(${ALLOWED_TYPES.join('|')})(\\([a-z0-9._/-]+\\))?!?: .{1,72}$`);

if (!pattern.test(header)) {
  console.error(
    [
      '',
      '✖ Git 提交信息不符合 Conventional Commits 规范:',
      `  当前首行: "${header}"`,
      '',
      '  要求格式: <type>(<optional-scope>): <subject>（冒号后的描述不超过 72 个字符，以动词开头）',
      `  允许 type: ${ALLOWED_TYPES.join(' | ')}`,
      '  推荐 scope: repo | docs | arch | core | vt | io | session | status | store | ffi | daemon | macos | render | input',
      '',
      '  正确示例:',
      '    docs(arch): 沉淀系统架构规范与审查结论',
      '    feat(daemon): 实现 PTY 宿主与字节环热重连',
      '    fix(input): 修复输入法候选窗定位偏移',
      '',
    ].join('\n'),
  );
  process.exit(1);
}
