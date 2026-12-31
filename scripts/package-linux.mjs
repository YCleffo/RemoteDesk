import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { chmodSync, copyFileSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import assert from 'node:assert/strict'

const root = resolve(import.meta.dirname, '..')
const web = join(root, 'apps/web')
const api = join(root, 'apps/server')
const run = (cmd, args, options = {}) => execFileSync(cmd, args, {
  cwd: root, timeout: 300000, windowsHide: true, encoding: 'utf8', ...options,
})
const git = (...args) => run('git', args).trim()
const candidate = process.argv.includes('--candidate')
const commit = git('rev-parse', 'HEAD')
function checkSource() {
  if (!candidate) {
    assert.equal(git('status', '--porcelain'), '', 'Release requires a clean checkout')
    assert.equal(git('rev-parse', 'HEAD'), commit)
  }
}
checkSource()
const output = join(root, 'target/packages')
mkdirSync(output, { recursive: true })
const name = 'RemoteDesk-linux-amd64-' + (candidate ? 'candidate' : commit)
const stage = mkdtempSync(join(output, name + '-'))
const dist = join(stage, 'web')
const npm = (...args) => run(process.execPath, [process.env.npm_execpath, ...args], {
  cwd: web, env: { ...process.env, REMOTEDESK_WEB_DIST: dist },
})
npm('run', 'build', '--', '--outDir', dist)
npm('run', 'check:release')
const server = join(stage, 'server')
run('go', ['build', '-mod=readonly', '-trimpath', '-o', server, './cmd/server'], {
  cwd: api, env: { ...process.env, GOOS: 'linux', GOARCH: 'amd64', CGO_ENABLED: '0' },
})
chmodSync(server, 0o755)
const build = JSON.parse(run('go', ['version', '-m', '-json', server]))
// Vue is also a peer of build tools. npm's --omit=dev can omit it from the SBOM.
const webBOM = JSON.parse(npm('sbom', '--sbom-format=cyclonedx', '--package-lock-only'))
const packages = JSON.parse(readFileSync(join(web, 'package-lock.json'), 'utf8')).packages
const licenses = (dir, name) => {
  const files = readdirSync(dir).filter(f => /^(LICEN[SC]E|COPYING|NOTICE)([.-][\w.-]+)?$/i.test(f))
  assert.ok(files.length, 'Missing notices for ' + name)
  return files.sort().map(f => {
    const path = join(dir, f)
    const info = lstatSync(path)
    assert.ok(info.isFile() && info.size > 0 && info.size <= 256 * 1024)
    return name + ' / ' + f + '\n\n' + readFileSync(path, 'utf8')
  }).join('\n')
}
const webNotices = ['Solar icons by 480 Design, CC BY 4.0\nhttps://icon-sets.iconify.design/solar/\nhttps://creativecommons.org/licenses/by/4.0/']
for (const [path, pkg] of Object.entries(packages)) {
  if (!path || pkg.dev) continue
  assert.ok(path.startsWith('node_modules/') && !path.includes('..') && !path.includes('\\'))
  const name = path.split('node_modules/').pop()
  assert.ok(webBOM.components.some(c => c.name === name && c.version === pkg.version), 'Missing web component ' + name)
  webNotices.push(licenses(join(web, path), name + ' ' + pkg.version))
}
writeFileSync(join(stage, 'WEB-NOTICES.txt'), webNotices.join('\n\n'))
const modules = run('go', ['list', '-mod=readonly', '-m', '-f', '{{.Dir}}', ...build.Deps.map(d => d.Path)], { cwd: api }).trim().split(/\r?\n/)
assert.ok(build.Deps.length && modules.length === build.Deps.length)
const notices = build.Deps.map((dep, i) => licenses(modules[i], dep.Path + ' ' + dep.Version))
notices.unshift(licenses(run('go', ['env', 'GOROOT'], { cwd: api }).trim(), build.GoVersion))
writeFileSync(join(stage, 'SERVER-NOTICES.txt'), notices.join('\n\n'))
writeFileSync(join(stage, 'web.cdx.json'), JSON.stringify(webBOM, null, 2))
writeFileSync(join(stage, 'server.cdx.json'), JSON.stringify({
  bomFormat: 'CycloneDX', specVersion: '1.5', version: 1,
  components: build.Deps.map(d => ({
    type: 'library', name: d.Path, version: d.Version, purl: 'pkg:golang/' + d.Path + '@' + d.Version,
  })),
}, null, 2))
writeFileSync(join(stage, 'build.json'), JSON.stringify({ candidate, commit, go: build.GoVersion, node: process.version }))
mkdirSync(join(stage, 'ops'))
for (const file of [
  'nginx.conf', 'runtime.env.example', 'turnserver.conf.template', 'render-turn.py',
  'compose.yaml', 'docker.sh', 'web-container.conf', 'pg_hba.conf',
  'roles.sql', 'privileges.sql', 'backup.sh', 'restore.sh', 'probe.sh',
  'alert.py', 'remotedesk-alert@.service', 'remotedesk.service', 'remotedesk-probe.service', 'remotedesk-probe.timer',
  'remotedesk-backup.service', 'remotedesk-backup.timer',
]) {
  const source = join(root, 'infrastructure/production', file)
  assert.ok(lstatSync(source).isFile(), 'Expected a regular configuration file')
  copyFileSync(source, join(stage, 'ops', file))
}
checkSource()
const digest = file => createHash('sha256').update(readFileSync(file)).digest('hex')
const sums = readdirSync(stage, { recursive: true }).sort().flatMap(file => {
  const path = join(stage, file)
  const stat = lstatSync(path)
  if (stat.isDirectory()) return []
  assert.ok(stat.isFile())
  return [digest(path) + '  ' + file.replaceAll('\\', '/') + '\n']
})
writeFileSync(join(stage, 'SHA256SUMS'), sums.join(''))
const archive = stage + '.tar.gz'
// Windows ignores POSIX execute bits and its tar can ship server as 0666.
run(process.platform === 'win32' ? 'python' : 'python3', [
  '-I', join(root, 'scripts/archive-linux.py'), stage, archive,
])
writeFileSync(archive + '.sha256', digest(archive) + '  ' + archive.slice(output.length + 1) + '\n')
console.log(archive)
