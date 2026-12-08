# RemoteDesk

Browser-first remote desktop for explicitly enrolled, owner-authorized computers.

## Local development

RemoteDesk has an attended browser-to-Windows session path. An enrolled Windows
Host waits in the tray. Its owner explicitly permits viewing or viewing and
control for each session. The browser receives an H.264 screen track over
WebRTC. No viewer installation, Windows service, or unattended mode is part
of this development setup. The project is not for public deployment.

### Requirements
- Docker Desktop in Linux container mode, Git and Node.js 24 LTS with npm.
- Go 1.25+ is optional for native Go development.
- Windows x64, Visual Studio C++ Build Tools, Windows SDK and Rust MSVC
  are required to build the Windows agent.

From PowerShell at the repository root:

```powershell
.\scripts\dev.ps1
```

Open http://localhost:5173. API: http://127.0.0.1:8080/healthz.
Stop the development stack with `docker compose down`; database data is retained.

Generate an enrollment code from **Устройства** and run these commands in an
unlocked, non-elevated Windows console after [building the agent](apps/agent-windows/README.md):

```powershell
.\target\debug\remotedesk-agent.exe pair --name My-PC
.\target\debug\remotedesk-agent.exe host --display 0
```

In the browser, open the registered device, choose view-only or control, and
select **Подключиться**. Approve the request from the Windows tray. The browser
or tray can stop the session. For a phone or another computer, use the
[trusted LAN HTTPS setup](docs/DEVELOPMENT.md#attended-lan-acceptance).

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Development](docs/DEVELOPMENT.md)
- [Identity API](docs/IDENTITY.md)
- [Network and signaling](docs/NETWORK.md)
- [Security](docs/SECURITY.md)
- [Windows agent](apps/agent-windows/README.md)
- [Roadmap](docs/ROADMAP.md)

- [Files and clipboard contracts](docs/DATA.md)
- [Web client and PWA](docs/WEB.md)
- [Local release and production boundaries](docs/DEPLOYMENT.md)
- [Native Windows viewer](apps/native/README.md)
