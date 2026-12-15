# Physical ROG installer checklist

Run on the Windows 11 ROG from an elevated PowerShell. Use the new release installer for `SetupPath` and the preceding release installer for `PreviousSetupPath`:

```powershell
powershell.exe -ExecutionPolicy Bypass -File .\packaging\windows\test-rog-installer.ps1 `
  -SetupPath C:\Installers\lumislice-new-setup.exe `
  -PreviousSetupPath C:\Installers\lumislice-previous-setup.exe
```

The script runs fresh and upgrade passes for per-user and all-users installation. Every pass:

- checks installed executables, licences, samples and shortcut targets;
- checks `.lmsproj` registration, installed CLI startup and headless GUI CTB export;
- asks the operator to confirm desktop and Start-menu launches and Vulkan viewport startup;
- asks the operator to save a cube project, reopen it through its file association and confirm the scene;
- uninstalls and checks file, shortcut and association cleanup.

At each manual prompt, complete the displayed actions and close Lumislice before pressing Enter. Leave installer evidence under the timestamped `Lumislice-ROG-*` desktop directory: Windows/GPU/driver details, installer SHA-256 hashes, install/upgrade logs, CTB exports and saved projects.

KI-4 physical validation remains open until this matrix has run on the ROG and its evidence has been reviewed. Physical-printer results are recorded separately.
