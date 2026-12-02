#!/usr/bin/env node
/**
 * 把 Deck 的账号库同步进 WorkDaddy。
 *
 * 背景：两边存储格式不同——
 *   Deck      : ~/.wb-switch/accounts.json（明文 token）
 *   WorkDaddy : %APPDATA%/WorkDaddy/accounts/<uid>.info（客户端 auth 快照）
 *
 * 做法：不碰真实登录文件。为每个账号生成一份临时 auth 快照，用
 * `WBSWITCH_AUTH_FILE=<临时文件> node scripts/sync.js` 让 WorkDaddy 自己抓取。
 *
 * 用法：
 *   node scripts/sync-to-workdaddy.mjs --limit 1      # 先试一个
 *   node scripts/sync-to-workdaddy.mjs                # 全量
 *   node scripts/sync-to-workdaddy.mjs --dry          # 只打印计划
 */
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync, unlinkSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';

const args = process.argv.slice(2);
const has = (flag) => args.includes(flag);
const valueOf = (flag) => {
  const i = args.indexOf(flag);
  return i >= 0 ? args[i + 1] : undefined;
};

const dry = has('--dry');
const limit = Number(valueOf('--limit') ?? args.find((a) => /^\d+$/.test(a)) ?? 0);

const accountsPath = join(homedir(), '.wb-switch', 'accounts.json');
if (!existsSync(accountsPath)) {
  console.error(`找不到账号库: ${accountsPath}`);
  process.exit(1);
}
const store = JSON.parse(readFileSync(accountsPath, 'utf8'));
const accounts = (Array.isArray(store) ? store : store.accounts ?? []).filter(
  (a) => a && a.uid && (a.access_token || a.auth_raw),
);
if (!accounts.length) {
  console.error('账号库为空，或所有账号都没有 token');
  process.exit(1);
}

function findWorkDaddy() {
  const explicit = valueOf('--workdaddy') ?? process.env.WORKDADDY_HOME;
  const candidates = [
    explicit,
    join(process.env.LOCALAPPDATA ?? '', 'Programs', 'WorkDaddy'),
    'D:\\Users\\63469\\AppData\\Local\\Programs\\WorkDaddy',
    join(process.env.ProgramFiles ?? '', 'WorkDaddy'),
  ].filter(Boolean);
  for (const dir of candidates) {
    const script = join(dir, 'scripts', 'sync.js');
    if (existsSync(script)) return { dir, script };
  }
  return null;
}

const wd = findWorkDaddy();
if (!wd) {
  console.error('找不到 WorkDaddy 的 scripts/sync.js，用 --workdaddy <安装目录> 指定');
  process.exit(1);
}
const wdAccountsDir = join(process.env.APPDATA ?? join(homedir(), 'AppData', 'Roaming'), 'WorkDaddy', 'accounts');
mkdirSync(wdAccountsDir, { recursive: true });

/** 复刻 Deck 的 build_account_obj：profile 原样展开，uid/nickname 覆盖。 */
function buildAccount(acc) {
  const profile = typeof acc.profile_raw === 'object' && acc.profile_raw ? { ...acc.profile_raw } : {};
  return {
    ...profile,
    uid: acc.uid,
    nickname: acc.nickname ?? '',
    type: profile.type ?? 'personal',
    accountType: profile.accountType ?? '',
    idp: profile.idp ?? '',
    oneidAccountId: profile.oneidAccountId ?? '',
    areaInfoComplete: profile.areaInfoComplete ?? false,
    isCurrentOneIdEnterprise: profile.isCurrentOneIdEnterprise ?? false,
    isCurrentOneIdPersonal: profile.isCurrentOneIdPersonal ?? false,
    isFirstLogin: false,
    isCreator: profile.isCreator ?? false,
    isAdmin: profile.isAdmin ?? false,
    uin: profile.uin ?? '',
    phoneNumber: profile.phoneNumber ?? '',
    lastLogin: true,
    pluginEnabled: true,
    deployStatus: { statusCode: 0, statusMsg: '', detailMsg: '' },
    sso: { domain: '', domainModifiedTimes: 0 },
  };
}

function buildAuth(acc) {
  const raw = typeof acc.auth_raw === 'object' && acc.auth_raw ? acc.auth_raw : {};
  const inner = typeof raw.auth === 'object' && raw.auth ? raw.auth : raw;
  const now = Date.now();
  const expiresAt = acc.expiresAt ?? inner.expiresAt ?? 0;
  const refreshExpiresAt = acc.refreshExpiresAt ?? inner.refreshExpiresAt ?? expiresAt;
  return {
    ...inner,
    accessToken: acc.access_token ?? inner.accessToken ?? '',
    refreshToken: acc.refresh_token ?? inner.refreshToken ?? '',
    tokenType: acc.token_type ?? inner.tokenType ?? 'Bearer',
    domain: acc.domain ?? inner.domain ?? 'www.codebuddy.cn',
    lastRefreshTime: now,
    scope: inner.scope ?? 'openid profile offline_access email',
    expiresAt,
    expiresIn: Math.max(0, Math.floor((expiresAt - now) / 1000)),
    refreshExpiresAt,
    refreshExpiresIn: Math.max(0, Math.floor((refreshExpiresAt - now) / 1000)),
    notBeforePolicy: 0,
    sessionState: inner.sessionState ?? '',
  };
}

const plan = limit > 0 ? accounts.slice(0, limit) : accounts;
console.log(`待同步 ${plan.length} / 共 ${accounts.length} 个账号`);
console.log(`WorkDaddy: ${wd.dir}`);
console.log(`目标目录 : ${wdAccountsDir}`);

let ok = 0;
let fail = 0;
for (const acc of plan) {
  const label = `${String(acc.uid).slice(0, 8)} ${acc.nickname ?? acc.email ?? ''}`.trim();
  if (dry) {
    console.log(`[dry] ${label}`);
    continue;
  }
  const tmp = join(tmpdir(), `wd-sync-${acc.uid}.info`);
  try {
    const accountObj = buildAccount(acc);
    const payload = {
      account: accountObj,
      auth: buildAuth(acc),
      accounts: [accountObj],
      allAccounts: [accountObj],
    };
    writeFileSync(tmp, JSON.stringify(payload, null, 2), 'utf8');
    const out = execFileSync(process.execPath, [wd.script], {
      cwd: join(wd.dir, 'scripts'),
      env: { ...process.env, WBSWITCH_AUTH_FILE: tmp },
      encoding: 'utf8',
      timeout: 30000,
    });
    const parsed = JSON.parse(out.trim().split('\n').pop());
    const info = join(wdAccountsDir, `${acc.uid}.info`);
    const landed = existsSync(info);
    if (parsed.ok && landed) {
      ok += 1;
      console.log(`[ok]   ${label} → ${acc.uid}.info`);
    } else {
      fail += 1;
      console.log(`[fail] ${label} sync 返回 ok=${parsed.ok} 文件=${landed}`);
    }
  } catch (error) {
    fail += 1;
    console.log(`[fail] ${label} ${error.message.split('\n')[0]}`);
  } finally {
    try {
      unlinkSync(tmp);
    } catch {
      /* 临时文件清理失败不影响结果 */
    }
  }
}

console.log(`\n完成：成功 ${ok}，失败 ${fail}`);
console.log('打开 WorkDaddy 的账号面板即可看到新增账号；切换后需重启客户端生效。');
