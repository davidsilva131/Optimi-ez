$parameters = [ordered]@{
    Help = $false
    DryRun = $false
    Force = $false
    AllowWrite = $false
    Snapshot = 'after-ac6'
    Test = 'windows_read'
    GuestUser = ''
}
$parseErrors = @()

for ($index = 0; $index -lt $args.Count; $index++) {
    $argument = ([string]$args[$index]).ToLowerInvariant()
    switch -Exact -CaseSensitive ($argument) {
        '-h' { $parameters.Help = $true; break }
        '--help' { $parameters.Help = $true; break }
        '-dryrun' { $parameters.DryRun = $true; break }
        '--dry-run' { $parameters.DryRun = $true; break }
        '-force' { $parameters.Force = $true; break }
        '--force' { $parameters.Force = $true; break }
        '-allowwrite' { $parameters.AllowWrite = $true; break }
        '--allow-write' { $parameters.AllowWrite = $true; break }
        '-snapshot' {
            if ($index + 1 -ge $args.Count) {
                $parseErrors += 'Missing value for -Snapshot.'
            } else {
                $index++
                $parameters.Snapshot = [string]$args[$index]
            }
            break
        }
        '--snapshot' {
            if ($index + 1 -ge $args.Count) {
                $parseErrors += 'Missing value for --snapshot.'
            } else {
                $index++
                $parameters.Snapshot = [string]$args[$index]
            }
            break
        }
        '-test' {
            if ($index + 1 -ge $args.Count) {
                $parseErrors += 'Missing value for -Test.'
            } else {
                $index++
                $parameters.Test = [string]$args[$index]
            }
            break
        }
        '--test' {
            if ($index + 1 -ge $args.Count) {
                $parseErrors += 'Missing value for --test.'
            } else {
                $index++
                $parameters.Test = [string]$args[$index]
            }
            break
        }
        '-guestuser' {
            if ($index + 1 -ge $args.Count) {
                $parseErrors += 'Missing value for -GuestUser.'
            } else {
                $index++
                $parameters.GuestUser = [string]$args[$index]
            }
            break
        }
        '--guest-user' {
            if ($index + 1 -ge $args.Count) {
                $parseErrors += 'Missing value for --guest-user.'
            } else {
                $index++
                $parameters.GuestUser = [string]$args[$index]
            }
            break
        }
        default { $parseErrors += "Unknown argument: $argument" }
    }
}

function Show-Usage {
    @(
        'Usage: powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-vm-harness.ps1 [options]'
        ''
        'Options:'
        '  -h, --help                     Show this help.'
        '  -Snapshot, --snapshot <name>   Snapshot to restore. Default: after-ac6.'
        '  -Test, --test <name>            windows_read, windows_write, windows_registry or windows_ui. Default: windows_read.'
        '  -GuestUser, --guest-user <name> Guest account; auto-detected when omitted.'
        '  -DryRun, --dry-run              Print the plan without touching the VM or files.'
        '  -Force, --force                 Restore and start from the requested snapshot if the current snapshot differs.'
        '  -AllowWrite, --allow-write      Allow writes for windows_write or windows_registry only with host OPTIMI_VM_WRITE_TEST=1.'
        ''
        'The current snapshot name and UUID must match the requested snapshot unless -Force is supplied.'
        'The harness restores and verifies the selected snapshot before and after each run.'
        'windows_write and windows_registry are destructive only with -AllowWrite and host OPTIMI_VM_WRITE_TEST=1; otherwise the guest variable is absent and the test refuses before writes.'
        'When armed, windows_write launches the guest test elevated through a UAC-approved Start-Process -Verb RunAs, captures and approves the prompt, and records elevated integrity evidence.'
        'windows_ui builds the release UI and worker, runs the ui_manifest test, and verifies normal launch, read-only preview, cancelled UAC, and elevated-parent refusal without writing system state.'
        'Guest test files use C:\vmtest\<run-id> to avoid spaces in %TEMP%.'
        'All host-generated files, Cargo caches, and build outputs are kept under C:/Users/david/VMs/runs.'
    ) | ForEach-Object { [Console]::Out.WriteLine($_) }
}

if ($parameters.Help) {
    Show-Usage
    exit 0
}

if ($parseErrors.Count -gt 0) {
    foreach ($parseError in $parseErrors) {
        [Console]::Error.WriteLine($parseError)
    }
    Show-Usage
    exit 2
}

function Test-WriteTest {
    param([string]$Test)
    @('windows_write', 'windows_registry') -contains $Test
}

if (@('windows_read', 'windows_write', 'windows_registry', 'windows_ui') -notcontains $parameters.Test) {
    [Console]::Error.WriteLine('Test must be windows_read, windows_write, windows_registry, or windows_ui.')
    exit 2
}

if ($parameters.AllowWrite -and -not (Test-WriteTest -Test $parameters.Test)) {
    [Console]::Error.WriteLine('-AllowWrite is only valid with -Test windows_write or windows_registry.')
    exit 2
}

if ([string]::IsNullOrWhiteSpace($parameters.Snapshot)) {
    [Console]::Error.WriteLine('Snapshot name must not be empty.')
    exit 2
}

function Get-GuestWriteGateValue {
    param([string]$Test, [bool]$AllowWrite, [AllowNull()][string]$HostValue)
    if ((Test-WriteTest -Test $Test) -and $AllowWrite -and $HostValue -ceq '1') {
        return $HostValue
    }
    return $null
}

$hostWriteGateValue = [System.Environment]::GetEnvironmentVariable('OPTIMI_VM_WRITE_TEST', 'Process')
$script:WriteGateValue = Get-GuestWriteGateValue -Test $parameters.Test -AllowWrite $parameters.AllowWrite -HostValue $hostWriteGateValue
$script:RunMode = if ($parameters.Test -eq 'windows_read') { 'read_only' } elseif ((Test-WriteTest -Test $parameters.Test) -and $null -ne $script:WriteGateValue) { 'destructive' } else { 'non_destructive' }
$elevatedWrite = ($parameters.Test -eq 'windows_write') -and ($null -ne $script:WriteGateValue)

$script:VmName = 'optimi-test'
$script:VBoxManage = 'C:\Program Files\Oracle\VirtualBox\VBoxManage.exe'
$script:GuestPasswordFile = 'C:\Users\david\VMs\optimi-test\.vm-password'
$script:RunsRoot = 'C:\Users\david\VMs\runs'
$script:Utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$script:GuestUserName = ''
$script:GuestDomain = ''
$script:Record = $null
$script:RecordPath = ''

if ($parameters.DryRun) {
    [Console]::Out.WriteLine('Dry run only. No VM commands or host file writes will be performed.')
    [Console]::Out.WriteLine("VM: $script:VmName")
    [Console]::Out.WriteLine("Snapshot: $($parameters.Snapshot)")
    [Console]::Out.WriteLine("Test: $($parameters.Test)")
    [Console]::Out.WriteLine("Planned mode: $script:RunMode")
    if ($null -eq $script:WriteGateValue) {
        [Console]::Out.WriteLine('Guest OPTIMI_VM_WRITE_TEST: <unset>')
    } else {
        [Console]::Out.WriteLine("Guest OPTIMI_VM_WRITE_TEST: $script:WriteGateValue")
    }
    if ($parameters.Test -eq 'windows_write') {
        if ($null -eq $script:WriteGateValue) {
            [Console]::Out.WriteLine('Launch: standard GuestControl run without OPTIMI_VM_WRITE_TEST; the test refuses before writing')
        } else {
            [Console]::Out.WriteLine('Elevated launch: UAC-approved Start-Process -Verb RunAs in the guest with consent.exe polling, UAC prompt screenshot, and keyboard approval')
        }
    }
    [Console]::Out.WriteLine('Guest test directory: C:\vmtest\<run-id>')
    [Console]::Out.WriteLine("Force: $($parameters.Force)")
    [Console]::Out.WriteLine('Clean boot after snapshot restore: start, poweroff, wait for poweroff, fresh start')
    if ($parameters.Test -eq 'windows_ui') {
        [Console]::Out.WriteLine('Build: cargo build --locked --release -p optimi-ez -p optimi-worker --message-format=json')
        [Console]::Out.WriteLine('Manifest check: cargo test --locked --release -p optimi-ez --test ui_manifest -- --nocapture')
    } else {
        [Console]::Out.WriteLine('Build: cargo test --locked -p optimi-windows --test ' + $parameters.Test + ' --no-run --message-format=json')
    }
    [Console]::Out.WriteLine('RUSTFLAGS: -C target-feature=+crt-static')
    [Console]::Out.WriteLine("Guest password file: $script:GuestPasswordFile (not read)")
    [Console]::Out.WriteLine("Run directory: $script:RunsRoot")
    exit 0
}

function Assert-RunPath {
    param([string]$Path)
    $root = [System.IO.Path]::GetFullPath($script:RunsRoot).TrimEnd([char[]]@('\', '/'))
    $fullPath = [System.IO.Path]::GetFullPath($Path)
    if (-not $fullPath.StartsWith($root + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to write outside the runs directory: $fullPath"
    }
}

function Write-RunRecord {
    $json = ConvertTo-Json -InputObject $script:Record -Depth 10
    [System.IO.File]::WriteAllText($script:RecordPath, $json, $script:Utf8NoBom)
}

function Invoke-VBox {
    param([string[]]$Arguments)
    $allArguments = @('--nologo') + $Arguments
    $outputLines = @(& $script:VBoxManage @allArguments 2>&1 | ForEach-Object { $_.ToString() })
    $exitCode = $LASTEXITCODE
    [pscustomobject]@{
        ExitCode = $exitCode
        Output = [string]::Join([System.Environment]::NewLine, $outputLines)
        Arguments = $allArguments
    }
}

function Invoke-VBoxChecked {
    param([string[]]$Arguments)
    $result = Invoke-VBox -Arguments $Arguments
    if ($result.ExitCode -ne 0) {
        throw "VBoxManage exited with code $($result.ExitCode): $($result.Output)"
    }
    $result.Output
}

function Invoke-VBoxBounded {
    param([string[]]$Arguments, [int]$TimeoutMilliseconds = 30000)
    $allArguments = @('--nologo') + $Arguments
    $argumentLine = [string]::Join(' ', @($allArguments | ForEach-Object { ConvertTo-ProcessArgument $_ }))
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $script:VBoxManage
    $startInfo.Arguments = $argumentLine
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $startInfo
    $null = $process.Start()
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit($TimeoutMilliseconds)) {
        try { $process.Kill() } catch { }
        $null = $process.WaitForExit(5000)
        $partialOutput = ''
        try {
            if ($stdoutTask.Wait(1000)) {
                $partialOutput = $stdoutTask.Result
            }
        } catch { }
        try {
            if ($stderrTask.Wait(1000)) {
                $stderrText = $stderrTask.Result
                if (-not [string]::IsNullOrEmpty($stderrText)) {
                    if (-not [string]::IsNullOrEmpty($partialOutput)) {
                        $partialOutput += [System.Environment]::NewLine
                    }
                    $partialOutput += $stderrText
                }
            }
        } catch { }
        throw "VBoxManage command timed out after $TimeoutMilliseconds ms: $($Arguments -join ' '). Output: $partialOutput"
    }
    $process.WaitForExit()
    $stdout = ''
    $stderr = ''
    try { $stdout = $stdoutTask.Result } catch { }
    try { $stderr = $stderrTask.Result } catch { }
    $output = $stdout
    if (-not [string]::IsNullOrEmpty($stderr)) {
        if (-not [string]::IsNullOrEmpty($output)) {
            $output += [System.Environment]::NewLine
        }
        $output += $stderr
    }
    [pscustomobject]@{
        ExitCode = $process.ExitCode
        Output = $output
        Arguments = $allArguments
    }
}

function ConvertFrom-VBoxValue {
    param([string]$Value)
    $valueText = $Value.Trim()
    if ($valueText.StartsWith('"')) {
        try {
            return ConvertFrom-Json -InputObject $valueText -ErrorAction Stop
        } catch {
            return $valueText.Trim('"')
        }
    }
    $valueText
}

function Get-MachineInfo {
    $text = Invoke-VBoxChecked -Arguments @('showvminfo', $script:VmName, '--machinereadable')
    $properties = @{}
    foreach ($line in ($text -split '\r?\n')) {
        if ($line -match '^(?<key>[^=]+)=(?<value>.*)$') {
            $properties[$matches.key] = ConvertFrom-VBoxValue -Value $matches.value
        }
    }
    $properties
}

function Get-VMState {
    $info = Get-MachineInfo
    [string]$info['VMState']
}

function Get-SnapshotCatalog {
    $text = Invoke-VBoxChecked -Arguments @('snapshot', $script:VmName, 'list', '--machinereadable')
    $snapshotData = @{}
    $currentName = $null
    $currentUuid = $null
    foreach ($line in ($text -split '\r?\n')) {
        if ($line -match '^SnapshotName(?<suffix>(?:-\d+)*)=(?<value>.*)$') {
            $key = $matches.suffix
            if (-not $snapshotData.ContainsKey($key)) {
                $snapshotData[$key] = @{}
            }
            $snapshotData[$key].Name = ConvertFrom-VBoxValue -Value $matches.value
        } elseif ($line -match '^SnapshotUUID(?<suffix>(?:-\d+)*)=(?<value>.*)$') {
            $key = $matches.suffix
            if (-not $snapshotData.ContainsKey($key)) {
                $snapshotData[$key] = @{}
            }
            $snapshotData[$key].UUID = ConvertFrom-VBoxValue -Value $matches.value
        } elseif ($line -match '^CurrentSnapshotName=(?<value>.*)$') {
            $currentName = ConvertFrom-VBoxValue -Value $matches.value
        } elseif ($line -match '^CurrentSnapshotUUID=(?<value>.*)$') {
            $currentUuid = ConvertFrom-VBoxValue -Value $matches.value
        }
    }
    $snapshots = @(
        foreach ($key in $snapshotData.Keys) {
            $entry = $snapshotData[$key]
            if ($entry.ContainsKey('Name') -and $entry.ContainsKey('UUID')) {
                [pscustomobject]@{ Name = $entry.Name; UUID = $entry.UUID }
            }
        }
    )
    [pscustomobject]@{
        Snapshots = $snapshots
        CurrentSnapshotName = $currentName
        CurrentSnapshotUUID = $currentUuid
    }
}

function Wait-ForVMState {
    param([string[]]$ExpectedStates, [int]$TimeoutSeconds = 120)
    $deadline = [System.DateTimeOffset]::UtcNow.AddSeconds($TimeoutSeconds)
    do {
        $state = Get-VMState
        if ($ExpectedStates -contains $state) {
            return $state
        }
        Start-Sleep -Seconds 2
    } while ([System.DateTimeOffset]::UtcNow -lt $deadline)
    throw "Timed out waiting for VM state $($ExpectedStates -join ', '); last state was $state."
}

function Stop-VMForSnapshotRestore {
    param([ValidateSet('before_run', 'after_run')][string]$Phase = 'after_run')
    $state = Get-VMState
    if ($state -eq 'poweroff') {
        return
    }
    $gracefulError = $null
    if ($state -eq 'paused') {
        try {
            $null = Invoke-VBoxChecked -Arguments @('controlvm', $script:VmName, 'resume')
            $state = 'running'
        } catch {
            $gracefulError = $_.Exception.Message
            if ((Get-VMState) -eq 'poweroff') {
                return
            }
        }
    }
    if ($null -eq $gracefulError -and $state -eq 'saved') {
        try {
            $null = Invoke-VBoxChecked -Arguments @('startvm', $script:VmName, '--type=headless')
            $state = Wait-ForVMState -ExpectedStates @('running', 'poweroff')
        } catch {
            $gracefulError = $_.Exception.Message
            if ((Get-VMState) -eq 'poweroff') {
                return
            }
        }
    }
    if ($null -eq $gracefulError -and $state -eq 'starting') {
        try {
            $state = Wait-ForVMState -ExpectedStates @('running', 'poweroff')
        } catch {
            $gracefulError = $_.Exception.Message
            if ((Get-VMState) -eq 'poweroff') {
                return
            }
        }
    }
    if ($null -eq $gracefulError -and $state -eq 'stopping') {
        try {
            $null = Wait-ForVMState -ExpectedStates @('poweroff')
            return
        } catch {
            $gracefulError = $_.Exception.Message
            if ((Get-VMState) -eq 'poweroff') {
                return
            }
        }
    }
    if ($null -eq $gracefulError -and $state -eq 'poweroff') {
        return
    }
    if ($null -eq $gracefulError -and $state -eq 'running') {
        try {
            $null = Invoke-VBoxChecked -Arguments @('controlvm', $script:VmName, 'acpipowerbutton')
            $null = Wait-ForVMState -ExpectedStates @('poweroff')
            return
        } catch {
            $gracefulError = $_.Exception.Message
            if ((Get-VMState) -eq 'poweroff') {
                return
            }
        }
    }
    if ($null -eq $gracefulError) {
        throw "Refusing snapshot restore while VM state is '$state'."
    }
    $state = Get-VMState
    if ($state -eq 'poweroff') {
        return
    }
    $poweroffArguments = @('controlvm', $script:VmName, 'poweroff')
    $commandName = if ($Phase -eq 'before_run') { 'poweroff_before' } else { 'poweroff_after' }
    $restorationName = if ($Phase -eq 'before_run') { 'poweroff_escalated_before_run' } else { 'poweroff_escalated_after_run' }
    $script:Record.commands[$commandName] = @('VBoxManage', '--nologo') + $poweroffArguments
    try {
        $null = Invoke-VBoxChecked -Arguments $poweroffArguments
    } catch {
        $poweroffError = $_.Exception.Message
        if ((Get-VMState) -eq 'poweroff') {
            return
        }
        throw "Graceful VM shutdown failed: $gracefulError. Poweroff escalation failed: $poweroffError"
    }
    $script:Record.restoration[$restorationName] = $true
    $null = Wait-ForVMState -ExpectedStates @('poweroff')
    [Console]::Error.WriteLine("Graceful VM shutdown did not complete; escalated to poweroff: $gracefulError")
}

function Assert-VMIsPoweredOff {
    $state = Get-VMState
    if ($state -ne 'poweroff') {
        throw "Refusing snapshot restore while VM state is '$state'."
    }
}

function Assert-CurrentSnapshot {
    param($ExpectedSnapshot)
    $catalog = Get-SnapshotCatalog
    if ($catalog.CurrentSnapshotName -cne $ExpectedSnapshot.Name -or $catalog.CurrentSnapshotUUID -ine $ExpectedSnapshot.UUID) {
        $actualName = if ($null -eq $catalog.CurrentSnapshotName) { '<none>' } else { [string]$catalog.CurrentSnapshotName }
        $actualUuid = if ($null -eq $catalog.CurrentSnapshotUUID) { '<none>' } else { [string]$catalog.CurrentSnapshotUUID }
        throw "Refusing to run: current snapshot is '$actualName' ($actualUuid), expected '$($ExpectedSnapshot.Name)' ($($ExpectedSnapshot.UUID))."
    }
    $catalog
}

function Assert-RequestedSnapshot {
    param($Catalog, $ExpectedSnapshot, [switch]$Force)
    if ($Catalog.CurrentSnapshotName -ceq $ExpectedSnapshot.Name -and $Catalog.CurrentSnapshotUUID -ieq $ExpectedSnapshot.UUID) {
        return
    }
    $actualName = if ($null -eq $Catalog.CurrentSnapshotName) { '<none>' } else { [string]$Catalog.CurrentSnapshotName }
    $actualUuid = if ($null -eq $Catalog.CurrentSnapshotUUID) { '<none>' } else { [string]$Catalog.CurrentSnapshotUUID }
    if (-not $Force) {
        throw "Refusing to run: current snapshot is '$actualName' ($actualUuid), requested snapshot is '$($ExpectedSnapshot.Name)' ($($ExpectedSnapshot.UUID)). Use -Force to restore the requested snapshot."
    }
    [Console]::Out.WriteLine("Force enabled; the VM will be restored from requested snapshot '$($ExpectedSnapshot.Name)'.")
}

function Start-VMHeadless {
    $state = Get-VMState
    if ($state -eq 'poweroff' -or $state -eq 'saved') {
        $null = Invoke-VBoxChecked -Arguments @('startvm', $script:VmName, '--type=headless')
    } elseif ($state -ne 'running') {
        throw "Cannot start VM from state '$state'."
    }
    $null = Wait-ForVMState -ExpectedStates @('running') -TimeoutSeconds 180
}

function Restart-VMForCleanBoot {
    $state = Get-VMState
    if ($state -eq 'starting') {
        $state = Wait-ForVMState -ExpectedStates @('running', 'poweroff') -TimeoutSeconds 180
    }
    if ($state -eq 'stopping') {
        $state = Wait-ForVMState -ExpectedStates @('poweroff') -TimeoutSeconds 180
    }
    if ($state -ne 'poweroff') {
        if ($state -ne 'running' -and $state -ne 'paused') {
            throw "Cannot force a clean boot from VM state '$state'."
        }
        $poweroffArguments = @('controlvm', $script:VmName, 'poweroff')
        $script:Record.commands.clean_boot_poweroff = @('VBoxManage', '--nologo') + $poweroffArguments
        try {
            $null = Invoke-VBoxChecked -Arguments $poweroffArguments
        } catch {
            $poweroffError = $_.Exception.Message
            $state = Get-VMState
            if ($state -ne 'poweroff' -and $state -ne 'stopping') {
                throw "Clean boot poweroff failed: $poweroffError"
            }
        }
        $state = Wait-ForVMState -ExpectedStates @('poweroff') -TimeoutSeconds 180
    }
    $state = Get-VMState
    if ($state -ne 'poweroff') {
        throw "Refusing clean start while VM state is '$state'."
    }
    $startArguments = @('startvm', $script:VmName, '--type=headless')
    $script:Record.commands.clean_boot_start = @('VBoxManage', '--nologo') + $startArguments
    $null = Invoke-VBoxChecked -Arguments $startArguments
    $null = Wait-ForVMState -ExpectedStates @('running') -TimeoutSeconds 180
    $script:Record.clean_boot = $true
}

function Get-GuestProperty {
    param([string]$Name)
    $text = Invoke-VBoxChecked -Arguments @('guestproperty', 'get', $script:VmName, $Name)
    $match = [System.Text.RegularExpressions.Regex]::Match($text, '(?m)^Value: ?(?<value>.*)$')
    if (-not $match.Success) {
        throw "Guest property '$Name' is unavailable: $text"
    }
    $match.Groups['value'].Value.Trim()
}

function Resolve-GuestIdentity {
    param([string]$LoggedInUsers)
    $identity = $parameters.GuestUser
    if ([string]::IsNullOrWhiteSpace($identity)) {
        if ([string]::IsNullOrWhiteSpace($LoggedInUsers)) {
            throw 'No logged-in guest account was reported; pass -GuestUser explicitly.'
        }
        $users = @($LoggedInUsers -split '[,;]' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
        if ($users.Count -ne 1) {
            throw 'Multiple or ambiguous guest accounts were reported; pass -GuestUser explicitly.'
        }
        $identity = $users[0]
    }
    if ($identity.Contains('\')) {
        $parts = $identity -split '\\', 2
        if ([string]::IsNullOrWhiteSpace($parts[0]) -or [string]::IsNullOrWhiteSpace($parts[1])) {
            throw 'GuestUser must be a username or DOMAIN\username.'
        }
        $script:GuestDomain = $parts[0]
        $script:GuestUserName = $parts[1]
    } else {
        $script:GuestUserName = $identity
    }
    if ([string]::IsNullOrWhiteSpace($script:GuestUserName)) {
        throw 'GuestUser must not be empty.'
    }
}

function Wait-ForGuestReady {
    param([int]$TimeoutSeconds = 180)
    $deadline = [System.DateTimeOffset]::UtcNow.AddSeconds($TimeoutSeconds)
    $lastGuestAdditionsProbe = 'not checked'
    $lastGuestUsersProbe = 'not checked'
    $lastGuestControlProbe = 'not attempted'
    $guestUserWasSpecified = -not [string]::IsNullOrWhiteSpace($parameters.GuestUser)
    if ($guestUserWasSpecified) {
        Resolve-GuestIdentity -LoggedInUsers ''
    }
    [Console]::Out.WriteLine("Waiting up to $TimeoutSeconds seconds for Guest Additions and the guest desktop.")
    do {
        if ([System.DateTimeOffset]::UtcNow -ge $deadline) {
            break
        }
        $guestAdditionsResult = Invoke-VBox -Arguments @('guestproperty', 'get', $script:VmName, '/VirtualBox/GuestAdd/Version')
        $guestAdditionsMatch = [System.Text.RegularExpressions.Regex]::Match($guestAdditionsResult.Output, '(?m)^Value: ?(?<value>.*)$')
        if ($guestAdditionsResult.ExitCode -eq 0 -and $guestAdditionsMatch.Success) {
            $guestAdditionsVersion = ConvertFrom-VBoxValue -Value $guestAdditionsMatch.Groups['value'].Value
            if (-not [string]::IsNullOrWhiteSpace($guestAdditionsVersion)) {
                $lastGuestAdditionsProbe = $guestAdditionsVersion
                $guestUsersResult = Invoke-VBox -Arguments @('guestproperty', 'get', $script:VmName, '/VirtualBox/GuestInfo/OS/LoggedInUsersList')
                $guestUsersMatch = [System.Text.RegularExpressions.Regex]::Match($guestUsersResult.Output, '(?m)^Value: ?(?<value>.*)$')
                if ($guestUsersResult.ExitCode -eq 0 -and $guestUsersMatch.Success) {
                    $loggedInUsers = ConvertFrom-VBoxValue -Value $guestUsersMatch.Groups['value'].Value
                    $lastGuestUsersProbe = "Value: '$loggedInUsers'"
                    if (-not $guestUserWasSpecified -and [string]::IsNullOrWhiteSpace($script:GuestUserName) -and -not [string]::IsNullOrWhiteSpace($loggedInUsers)) {
                        Resolve-GuestIdentity -LoggedInUsers $loggedInUsers
                    }
                    if ([string]::IsNullOrWhiteSpace($script:GuestUserName)) {
                        $lastGuestControlProbe = 'No logged-in guest account is available for automatic identity detection.'
                    } else {
                        $statArguments = @('guestcontrol', $script:VmName, 'stat', "--username=$script:GuestUserName", "--passwordfile=$script:GuestPasswordFile")
                        if ($script:GuestDomain) {
                            $statArguments += "--domain=$script:GuestDomain"
                        }
                        $statArguments += 'C:\Users\david'
                        $statResult = Invoke-VBox -Arguments $statArguments
                        if ($statResult.ExitCode -eq 0) {
                            if ([System.DateTimeOffset]::UtcNow -lt $deadline) {
                                return $loggedInUsers
                            }
                            $lastGuestControlProbe = 'guestcontrol stat succeeded after the readiness timeout.'
                        } else {
                            $lastGuestControlProbe = "VBoxManage exited with code $($statResult.ExitCode): $($statResult.Output)"
                        }
                    }
                } else {
                    $lastGuestUsersProbe = "VBoxManage exited with code $($guestUsersResult.ExitCode): $($guestUsersResult.Output)"
                    $lastGuestControlProbe = 'Guest identity could not be resolved because the logged-in users property is unavailable.'
                }
            } else {
                $lastGuestAdditionsProbe = $guestAdditionsResult.Output
            }
        } else {
            $lastGuestAdditionsProbe = "VBoxManage exited with code $($guestAdditionsResult.ExitCode): $($guestAdditionsResult.Output)"
        }
        if ([System.DateTimeOffset]::UtcNow -ge $deadline) {
            break
        }
        Start-Sleep -Seconds 2
    } while ($true)
    throw "Timed out after $TimeoutSeconds seconds waiting for Guest Additions and the guest desktop. Last Guest Additions probe: $lastGuestAdditionsProbe. Last logged-in users property probe: $lastGuestUsersProbe. Last guestcontrol stat for C:\Users\david: $lastGuestControlProbe."
}

function Invoke-GuestProcess {
    param([string]$Executable, [string[]]$Arguments = @(), [int]$TimeoutMilliseconds = 120000, [int]$HostTimeoutMilliseconds = 0, [switch]$AllowFailure)
    $guestArguments = @(
        'guestcontrol', $script:VmName, 'run',
        "--exe=$Executable",
        "--username=$script:GuestUserName",
        "--passwordfile=$script:GuestPasswordFile",
        '--wait-stdout', '--wait-stderr', "--timeout=$TimeoutMilliseconds"
    )
    if ($script:GuestDomain) {
        $guestArguments += "--domain=$script:GuestDomain"
    }
    $guestArguments += '--'
    $guestArguments += $Arguments
    if ($HostTimeoutMilliseconds -gt 0) {
        $result = Invoke-VBoxBounded -Arguments $guestArguments -TimeoutMilliseconds $HostTimeoutMilliseconds
    } else {
        $result = Invoke-VBox -Arguments $guestArguments
    }
    if (-not $AllowFailure -and $result.ExitCode -ne 0) {
        throw "Guest command exited with code $($result.ExitCode): $($result.Output)"
    }
    $result
}

function Invoke-GuestFileTransfer {
    param([string[]]$Arguments)
    $result = Invoke-VBox -Arguments $Arguments
    if ($result.ExitCode -ne 0) {
        throw "Guest file transfer exited with code $($result.ExitCode): $($result.Output)"
    }
    $result.Output
}

function Get-GuestAuthArguments {
    $auth = @("--username=$script:GuestUserName", "--passwordfile=$script:GuestPasswordFile")
    if ($script:GuestDomain) {
        $auth += "--domain=$script:GuestDomain"
    }
    $auth
}

function ConvertTo-ProcessArgument {
    param([string]$Value)
    if ($Value -match '[\s"]') {
        return '"' + ($Value -replace '"', '\"') + '"'
    }
    $Value
}

function Start-VBoxBackground {
    param([string[]]$Arguments, [string]$StdoutPath, [string]$StderrPath)
    $allArguments = @('--nologo') + $Arguments
    $argumentLine = [string]::Join(' ', @($allArguments | ForEach-Object { ConvertTo-ProcessArgument $_ }))
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $script:VBoxManage
    $startInfo.Arguments = $argumentLine
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true
    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $startInfo
    $null = $process.Start()
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    [pscustomobject]@{
        Process = $process
        Arguments = $allArguments
        StdoutTask = $stdoutTask
        StderrTask = $stderrTask
        StdoutPath = $StdoutPath
        StderrPath = $StderrPath
    }
}

function Complete-VBoxBackground {
    param($Run, [int]$TimeoutMilliseconds)
    if (-not $Run.Process.WaitForExit($TimeoutMilliseconds)) {
        try { $Run.Process.Kill() } catch { }
        throw 'Background VBoxManage command timed out.'
    }
    $Run.Process.WaitForExit()
    $stdout = $Run.StdoutTask.Result
    $stderr = $Run.StderrTask.Result
    [System.IO.File]::WriteAllText($Run.StdoutPath, $stdout, $script:Utf8NoBom)
    [System.IO.File]::WriteAllText($Run.StderrPath, $stderr, $script:Utf8NoBom)
    $Run.Process.ExitCode
}

function Stop-VBoxBackground {
    param($Run, [int]$TimeoutMilliseconds = 5000)
    if (-not $Run.Process.HasExited) {
        try { $Run.Process.Kill() } catch { }
    }
    $null = $Run.Process.WaitForExit($TimeoutMilliseconds)
    $stdout = ''
    $stderr = ''
    try {
        if ($Run.StdoutTask.Wait(1000)) { $stdout = $Run.StdoutTask.Result }
    } catch { }
    try {
        if ($Run.StderrTask.Wait(1000)) { $stderr = $Run.StderrTask.Result }
    } catch { }
    [System.IO.File]::WriteAllText($Run.StdoutPath, $stdout, $script:Utf8NoBom)
    [System.IO.File]::WriteAllText($Run.StderrPath, $stderr, $script:Utf8NoBom)
    if ($Run.Process.HasExited) {
        return $Run.Process.ExitCode
    }
    return $null
}

function Stop-VBoxBackgroundForRecord {
    param($Run, [string]$StdoutPath, [string]$StderrPath)
    $exitCode = Stop-VBoxBackground -Run $Run
    $stdout = Get-TextFileOrEmpty -Path $StdoutPath
    $stderr = Get-TextFileOrEmpty -Path $StderrPath
    $output = $stdout
    if (-not [string]::IsNullOrEmpty($stderr)) {
        if (-not [string]::IsNullOrEmpty($output)) {
            $output += [System.Environment]::NewLine
        }
        $output += $stderr
    }
    [pscustomobject]@{
        ExitCode = $exitCode
        Stdout = $stdout
        Stderr = $stderr
        Output = $output
    }
}

function Set-ElevatedTriggerResult {
    param($Result)
    $script:Record.test.elevated.trigger_exit_code = $Result.ExitCode
    $script:Record.test.elevated.trigger_stdout = $Result.Stdout
    $script:Record.test.elevated.trigger_stderr = $Result.Stderr
    $script:Record.test.guestcontrol_exit_code = $Result.ExitCode
    $script:Record.test.guestcontrol_output = $Result.Output
}

function Invoke-CargoWithEnvironment {
    param(
        [string]$Executable,
        [string[]]$Arguments,
        [string]$WorkingDirectory,
        [string]$CargoHome,
        [string]$CargoTarget,
        [string]$TempDir,
        [string]$StdoutPath,
        [string]$StderrPath
    )
    $environmentNames = @('CARGO_HOME', 'CARGO_TARGET_DIR', 'RUSTFLAGS', 'TEMP', 'TMP', 'TMPDIR')
    $previousEnvironment = @{}
    foreach ($name in $environmentNames) {
        $previousEnvironment[$name] = [System.Environment]::GetEnvironmentVariable($name, 'Process')
    }
    try {
        [System.Environment]::SetEnvironmentVariable('CARGO_HOME', $CargoHome, 'Process')
        [System.Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $CargoTarget, 'Process')
        [System.Environment]::SetEnvironmentVariable('RUSTFLAGS', '-C target-feature=+crt-static', 'Process')
        [System.Environment]::SetEnvironmentVariable('TEMP', $TempDir, 'Process')
        [System.Environment]::SetEnvironmentVariable('TMP', $TempDir, 'Process')
        [System.Environment]::SetEnvironmentVariable('TMPDIR', $TempDir, 'Process')
        $argumentLine = [string]::Join(' ', @($Arguments | ForEach-Object { ConvertTo-ProcessArgument $_ }))
        $process = Start-Process -FilePath $Executable -ArgumentList $argumentLine -WorkingDirectory $WorkingDirectory -NoNewWindow -Wait -PassThru -RedirectStandardOutput $StdoutPath -RedirectStandardError $StderrPath
        return $process
    } finally {
        foreach ($name in $environmentNames) {
            [System.Environment]::SetEnvironmentVariable($name, $previousEnvironment[$name], 'Process')
        }
    }
}

function Get-TextFileOrEmpty {
    param([string]$Path)
    if (Test-Path -LiteralPath $Path -PathType Leaf) {
        return [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
    }
    return ''
}

function Get-ArtifactIdentity {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path
    $version = $item.VersionInfo
    [ordered]@{
        path = $Path
        sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
        length = $item.Length
        file_version = $version.FileVersion
        product_version = $version.ProductVersion
        product_name = $version.ProductName
        file_description = $version.FileDescription
    }
}

function Wait-ForGuestPath {
    param([string]$GuestPath, [int]$TimeoutSeconds, $ProcessToWatch, [int]$HostTimeoutMilliseconds = 0)
    $deadline = [System.DateTimeOffset]::UtcNow.AddSeconds($TimeoutSeconds)
    while ([System.DateTimeOffset]::UtcNow -lt $deadline) {
        if ($null -ne $ProcessToWatch -and $ProcessToWatch.HasExited) {
            return $false
        }
        $statArguments = @('guestcontrol', $script:VmName, 'stat') + (Get-GuestAuthArguments) + @($GuestPath)
        if ($HostTimeoutMilliseconds -gt 0) {
            $statResult = Invoke-VBoxBounded -Arguments $statArguments -TimeoutMilliseconds $HostTimeoutMilliseconds
        } else {
            $statResult = Invoke-VBox -Arguments $statArguments
        }
        if ($statResult.ExitCode -eq 0) {
            return $true
        }
        Start-Sleep -Milliseconds 1000
    }
    return $false
}

function Wait-ForGuestConsent {
    param([string]$GuestScriptPath, [int]$TimeoutSeconds = 90, $ProcessToWatch)
    $deadline = [System.DateTimeOffset]::UtcNow.AddSeconds($TimeoutSeconds)
    $lastProbe = 'not attempted'
    while ([System.DateTimeOffset]::UtcNow -lt $deadline) {
        if ($null -ne $ProcessToWatch -and $ProcessToWatch.HasExited) {
            return [pscustomobject]@{ Seen = $false; TriggerExited = $true; BindingFailed = $false; Pid = $null; StartTimeUtc = $null; LaunchStartUtc = $null; LastProbe = $lastProbe }
        }
        $probe = Invoke-GuestProcess -Executable 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $GuestScriptPath, '-Mode', 'poll-consent') -TimeoutMilliseconds 30000 -HostTimeoutMilliseconds 40000 -AllowFailure
        $lastProbe = "exit=$($probe.ExitCode) output=$($probe.Output)"
        if ($probe.Output -match 'consent-(ambiguous|unrelated|unverifiable|present|launch-unreadable)') {
            return [pscustomobject]@{ Seen = $false; TriggerExited = $false; BindingFailed = $true; Pid = $null; StartTimeUtc = $null; LaunchStartUtc = $null; LastProbe = $lastProbe }
        }
        $boundMatch = [System.Text.RegularExpressions.Regex]::Match($probe.Output, 'consent-bound\s+pid=(?<pid>\d+)\s+start_utc=(?<start>\S+)\s+launch_start_utc=(?<launch>\S+)')
        if ($probe.ExitCode -eq 0 -and $boundMatch.Success) {
            $startValid = $false
            $launchValid = $false
            $startUtc = [System.DateTimeOffset]::MinValue
            $launchUtc = [System.DateTimeOffset]::MinValue
            try {
                $startUtc = [System.DateTimeOffset]::Parse($boundMatch.Groups['start'].Value, [System.Globalization.CultureInfo]::InvariantCulture)
                $startValid = $true
            } catch { }
            try {
                $launchUtc = [System.DateTimeOffset]::Parse($boundMatch.Groups['launch'].Value, [System.Globalization.CultureInfo]::InvariantCulture)
                $launchValid = $true
            } catch { }
            if ($startValid -and $launchValid -and $startUtc.UtcDateTime -gt $launchUtc.UtcDateTime) {
                return [pscustomobject]@{ Seen = $true; TriggerExited = $false; BindingFailed = $false; Pid = [int]$boundMatch.Groups['pid'].Value; StartTimeUtc = $boundMatch.Groups['start'].Value; LaunchStartUtc = $boundMatch.Groups['launch'].Value; LastProbe = $lastProbe }
            }
            return [pscustomobject]@{ Seen = $false; TriggerExited = $false; BindingFailed = $true; Pid = $null; StartTimeUtc = $null; LaunchStartUtc = $null; LastProbe = $lastProbe }
        }
        Start-Sleep -Milliseconds 1000
    }
    return [pscustomobject]@{ Seen = $false; TriggerExited = $false; BindingFailed = $false; Pid = $null; StartTimeUtc = $null; LaunchStartUtc = $null; LastProbe = $lastProbe }
}

$startedAt = [System.DateTimeOffset]::UtcNow
$runId = $startedAt.ToString('yyyyMMddTHHmmssfffZ', [System.Globalization.CultureInfo]::InvariantCulture) + '_' + $parameters.Test + '_' + [guid]::NewGuid().ToString('N')
$runDirectory = Join-Path $script:RunsRoot $runId
$recordPath = Join-Path $runDirectory 'run.json'
$cargoHome = Join-Path $script:RunsRoot '.cargo'
$cargoTarget = Join-Path $script:RunsRoot 'cargo-target'
$tempDirectory = Join-Path $runDirectory 'temp'
$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))

Assert-RunPath -Path $runDirectory
Assert-RunPath -Path $recordPath
Assert-RunPath -Path $cargoHome
Assert-RunPath -Path $cargoTarget
Assert-RunPath -Path $tempDirectory
[System.IO.Directory]::CreateDirectory($runDirectory) | Out-Null
[System.IO.Directory]::CreateDirectory($cargoHome) | Out-Null
[System.IO.Directory]::CreateDirectory($cargoTarget) | Out-Null
[System.IO.Directory]::CreateDirectory($tempDirectory) | Out-Null

$script:RecordPath = $recordPath
$script:Record = [ordered]@{
    schema_version = 1
    run_id = $runId
    mode = $script:RunMode
    started_at_utc = $startedAt.ToString('o')
    finished_at_utc = $null
    vm = [ordered]@{ name = $script:VmName; uuid = $null; state_before = $null }
    clean_boot = $false
    snapshot = [ordered]@{
        requested_name = $parameters.Snapshot
        force_reset = [bool]$parameters.Force
        name = $null
        uuid = $null
        current_before = $null
        verified_before_test = $false
        verified_before_test_at_utc = $null
        current_after = $null
        verified_after_run = $false
        verified_after_run_at_utc = $null
    }
    guest = [ordered]@{
        windows_product = $null
        windows_build = $null
        logged_in_users = $null
        execution_identity = $null
        integrity_groups = $null
        elevated_integrity_groups = $null
    }
    build = [ordered]@{
        command = $null
        rustflags = '-C target-feature=+crt-static'
        exit_code = $null
        artifact = $null
        worker_artifact = $null
        stdout = $null
        stderr = $null
    }
    ui = [ordered]@{
        artifacts = $null
        manifest_verification = $null
        normal_launch = $null
        elevated_parent = $null
        uac_prompt_screenshot = $null
        uac_elevated_screenshot = $null
        elevated_trigger_exit_code = $null
        uac_cancel_key = $null
        uac_approve_key = $null
    }
    test = [ordered]@{
        name = $parameters.Test
        mode = $script:RunMode
        command = $null
        arguments = @('--ignored', '--nocapture', '--test-threads=1')
        environment = [ordered]@{ OPTIMI_VM_WRITE_TEST = $script:WriteGateValue }
        guestcontrol_exit_code = $null
        guestcontrol_output = $null
        exit_code = $null
        stdout = $null
        stderr = $null
        elevated = $null
    }
    commands = [ordered]@{
        restore_before = $null
        clean_boot_poweroff = $null
        clean_boot_start = $null
        poweroff_before = $null
        copyto_binary = $null
        copyto_wrapper = $null
        copyto_elevated_trigger = $null
        copyto_ui_executable = $null
        copyto_ui_worker = $null
        copyto_guest_script = $null
        test = $null
        write_elevated_trigger = $null
        write_uac_prompt_screenshot = $null
        write_uac_approve_key = $null
        ui_normal_run = $null
        ui_elevated_trigger = $null
        uac_prompt_screenshot = $null
        uac_cancel_key = $null
        uac_elevated_screenshot = $null
        uac_approve_key = $null
        copyfrom_stdout = $null
        copyfrom_stderr = $null
        copyfrom_exit_code = $null
        copyfrom_elevated_integrity_groups = $null
        copyfrom_normal_result = $null
        copyfrom_elevated_result = $null
        poweroff_after = $null
        restore_after = $null
    }
    restoration = [ordered]@{
        before_run = 'pending'
        after_run = 'pending'
        verified_after_run = $false
        poweroff_escalated_before_run = $false
        poweroff_escalated_after_run = $false
    }
    outcome = 'in_progress'
    errors = @()
}

$targetSnapshot = $null
$snapshotRestoreRequired = $false
$operationError = $null
$restorationError = $null
$recordError = $null

try {
    Write-RunRecord
    if (-not (Test-Path -LiteralPath $script:VBoxManage -PathType Leaf)) {
        throw "VBoxManage was not found at '$script:VBoxManage'."
    }
    if (-not (Test-Path -LiteralPath (Join-Path $repoRoot 'Cargo.toml') -PathType Leaf)) {
        throw "Cargo workspace was not found at '$repoRoot'."
    }
    if (-not (Test-Path -LiteralPath (Join-Path $repoRoot 'Cargo.lock') -PathType Leaf)) {
        throw "Cargo.lock was not found at '$repoRoot'."
    }
    $cargoCommand = Get-Command 'cargo.exe' -ErrorAction SilentlyContinue
    if ($null -eq $cargoCommand) {
        throw 'cargo.exe was not found on PATH.'
    }
    if (-not (Test-Path -LiteralPath $script:GuestPasswordFile -PathType Leaf)) {
        throw "Guest password file was not found at '$script:GuestPasswordFile'."
    }

    $machineInfo = Get-MachineInfo
    $script:Record.vm.uuid = $machineInfo['UUID']
    $script:Record.vm.state_before = $machineInfo['VMState']
    $catalog = Get-SnapshotCatalog
    $matchingSnapshots = @($catalog.Snapshots | Where-Object { $_.Name -ceq $parameters.Snapshot })
    if ($matchingSnapshots.Count -ne 1) {
        throw "Expected exactly one snapshot named '$($parameters.Snapshot)', found $($matchingSnapshots.Count)."
    }
    $targetSnapshot = $matchingSnapshots[0]
    $script:Record.snapshot.name = $targetSnapshot.Name
    $script:Record.snapshot.uuid = $targetSnapshot.UUID
    $script:Record.snapshot.current_before = [ordered]@{
        name = $catalog.CurrentSnapshotName
        uuid = $catalog.CurrentSnapshotUUID
    }
    Assert-RequestedSnapshot -Catalog $catalog -ExpectedSnapshot $targetSnapshot -Force:$parameters.Force
    Write-RunRecord

    $snapshotRestoreRequired = $true
    $null = Stop-VMForSnapshotRestore -Phase before_run
    Assert-VMIsPoweredOff
    $restoreBefore = @('snapshot', $script:VmName, 'restore', $targetSnapshot.UUID)
    $script:Record.commands.restore_before = @('VBoxManage', '--nologo') + $restoreBefore
    $null = Invoke-VBoxChecked -Arguments $restoreBefore
    $verifiedBefore = Assert-CurrentSnapshot -ExpectedSnapshot $targetSnapshot
    $script:Record.snapshot.verified_before_test = $true
    $script:Record.snapshot.verified_before_test_at_utc = [System.DateTimeOffset]::UtcNow.ToString('o')
    $script:Record.snapshot.current_after = [ordered]@{
        name = $verifiedBefore.CurrentSnapshotName
        uuid = $verifiedBefore.CurrentSnapshotUUID
    }
    $script:Record.restoration.before_run = 'verified'
    Write-RunRecord

    Start-VMHeadless
    Restart-VMForCleanBoot
    Write-RunRecord
    $loggedInUsers = Wait-ForGuestReady -TimeoutSeconds 180
    $product = Get-GuestProperty -Name '/VirtualBox/GuestInfo/OS/Product'
    $build = Get-GuestProperty -Name '/VirtualBox/GuestInfo/OS/Release'
    $script:Record.guest.windows_product = $product
    $script:Record.guest.windows_build = $build
    $script:Record.guest.logged_in_users = $loggedInUsers

    $identityResult = Invoke-GuestProcess -Executable 'C:\Windows\System32\whoami.exe'
    $identity = $identityResult.Output.Trim()
    if ([string]::IsNullOrWhiteSpace($identity)) {
        throw 'The guest process identity could not be read.'
    }
    $script:Record.guest.execution_identity = $identity

    if ($parameters.Test -eq 'windows_write') {
        $groupsResult = Invoke-GuestProcess -Executable 'C:\Windows\System32\whoami.exe' -Arguments @('/groups')
        $script:Record.guest.integrity_groups = $groupsResult.Output
    }
    Write-RunRecord

    if ($parameters.Test -eq 'windows_ui') {
        $uiBuildArguments = @('build', '--locked', '--release', '-p', 'optimi-ez', '-p', 'optimi-worker', '--message-format=json')
        $uiBuildStdoutPath = Join-Path $runDirectory 'ui-build.stdout'
        $uiBuildStderrPath = Join-Path $runDirectory 'ui-build.stderr'
        Assert-RunPath -Path $uiBuildStdoutPath
        Assert-RunPath -Path $uiBuildStderrPath
        $script:Record.build.command = [ordered]@{
            executable = $cargoCommand.Source
            arguments = $uiBuildArguments
            working_directory = $repoRoot
            environment = [ordered]@{ RUSTFLAGS = '-C target-feature=+crt-static'; CARGO_HOME = $cargoHome; CARGO_TARGET_DIR = $cargoTarget }
        }
        $uiBuildProcess = Invoke-CargoWithEnvironment -Executable $cargoCommand.Source -Arguments $uiBuildArguments -WorkingDirectory $repoRoot -CargoHome $cargoHome -CargoTarget $cargoTarget -TempDir $tempDirectory -StdoutPath $uiBuildStdoutPath -StderrPath $uiBuildStderrPath
        $script:Record.build.exit_code = $uiBuildProcess.ExitCode
        $script:Record.build.stdout = [System.IO.File]::ReadAllText($uiBuildStdoutPath, [System.Text.Encoding]::UTF8)
        $script:Record.build.stderr = [System.IO.File]::ReadAllText($uiBuildStderrPath, [System.Text.Encoding]::UTF8)
        Write-RunRecord
        if ($uiBuildProcess.ExitCode -ne 0) {
            throw "Release UI and worker build failed with exit code $($uiBuildProcess.ExitCode)."
        }

        $uiArtifactPath = $null
        $workerArtifactPath = $null
        foreach ($line in ($script:Record.build.stdout -split '\r?\n')) {
            if ([string]::IsNullOrWhiteSpace($line)) {
                continue
            }
            try {
                $message = ConvertFrom-Json -InputObject $line -ErrorAction Stop
            } catch {
                continue
            }
            if ($message.reason -ne 'compiler-artifact' -or -not $message.executable) {
                continue
            }
            $kinds = @($message.target.kind)
            if ($kinds -notcontains 'bin') {
                continue
            }
            if ($message.target.name -eq 'optimi-ez') {
                $uiArtifactPath = [string]$message.executable
            } elseif ($message.target.name -eq 'optimi-worker') {
                $workerArtifactPath = [string]$message.executable
            }
        }
        if ([string]::IsNullOrWhiteSpace($uiArtifactPath) -or [string]::IsNullOrWhiteSpace($workerArtifactPath)) {
            throw 'Expected release UI and worker executables from the build output.'
        }
        $uiArtifactPath = [System.IO.Path]::GetFullPath($uiArtifactPath)
        $workerArtifactPath = [System.IO.Path]::GetFullPath($workerArtifactPath)
        foreach ($artifactPath in @($uiArtifactPath, $workerArtifactPath)) {
            if (-not (Test-Path -LiteralPath $artifactPath -PathType Leaf)) {
                throw "Cargo reported a missing release executable: $artifactPath"
            }
            Assert-RunPath -Path $artifactPath
        }
        $script:Record.build.artifact = $uiArtifactPath
        $script:Record.build.worker_artifact = $workerArtifactPath
        Write-RunRecord

        $manifestArguments = @('test', '--locked', '--release', '-p', 'optimi-ez', '--test', 'ui_manifest', '--', '--nocapture')
        $manifestStdoutPath = Join-Path $runDirectory 'ui-manifest.stdout'
        $manifestStderrPath = Join-Path $runDirectory 'ui-manifest.stderr'
        Assert-RunPath -Path $manifestStdoutPath
        Assert-RunPath -Path $manifestStderrPath
        $manifestProcess = Invoke-CargoWithEnvironment -Executable $cargoCommand.Source -Arguments $manifestArguments -WorkingDirectory $repoRoot -CargoHome $cargoHome -CargoTarget $cargoTarget -TempDir $tempDirectory -StdoutPath $manifestStdoutPath -StderrPath $manifestStderrPath
        $manifestStdout = [System.IO.File]::ReadAllText($manifestStdoutPath, [System.Text.Encoding]::UTF8)
        $manifestStderr = [System.IO.File]::ReadAllText($manifestStderrPath, [System.Text.Encoding]::UTF8)
        $uiArtifacts = [ordered]@{
            ui = Get-ArtifactIdentity -Path $uiArtifactPath
            worker = Get-ArtifactIdentity -Path $workerArtifactPath
        }
        $script:Record.ui.artifacts = $uiArtifacts
        $script:Record.ui.manifest_verification = [ordered]@{
            command = [ordered]@{
                executable = $cargoCommand.Source
                arguments = $manifestArguments
                working_directory = $repoRoot
                environment = [ordered]@{ RUSTFLAGS = '-C target-feature=+crt-static'; CARGO_HOME = $cargoHome; CARGO_TARGET_DIR = $cargoTarget }
            }
            artifact = $uiArtifacts.ui
            exit_code = $manifestProcess.ExitCode
            stdout = $manifestStdout
            stderr = $manifestStderr
        }
        Write-RunRecord
        if ($manifestProcess.ExitCode -ne 0) {
            throw "ui_manifest test failed with exit code $($manifestProcess.ExitCode)."
        }

        $guestScriptHostPath = Join-Path $repoRoot 'scripts\verify-ui-privilege.ps1'
        if (-not (Test-Path -LiteralPath $guestScriptHostPath -PathType Leaf)) {
            throw "The guest UI verification script was not found at '$guestScriptHostPath'."
        }
        $guestWorkDirectory = Join-Path 'C:\vmtest' $runId
        $guestExePath = Join-Path $guestWorkDirectory 'optimi-ez.exe'
        $guestWorkerPath = Join-Path $guestWorkDirectory 'optimi-worker.exe'
        $guestScriptPath = Join-Path $guestWorkDirectory 'verify-ui-privilege.ps1'
        $authArguments = Get-GuestAuthArguments

        $makeGuestDirectoryArguments = @('guestcontrol', $script:VmName, 'mkdir', '--parents') + $authArguments + @($guestWorkDirectory)
        $null = Invoke-GuestFileTransfer -Arguments $makeGuestDirectoryArguments

        $copyUiArguments = @('guestcontrol', $script:VmName, 'copyto') + $authArguments + @($uiArtifactPath, $guestExePath)
        $script:Record.commands.copyto_ui_executable = @('VBoxManage', '--nologo') + $copyUiArguments
        $null = Invoke-GuestFileTransfer -Arguments $copyUiArguments
        $copyWorkerArguments = @('guestcontrol', $script:VmName, 'copyto') + $authArguments + @($workerArtifactPath, $guestWorkerPath)
        $script:Record.commands.copyto_ui_worker = @('VBoxManage', '--nologo') + $copyWorkerArguments
        $null = Invoke-GuestFileTransfer -Arguments $copyWorkerArguments
        $copyScriptArguments = @('guestcontrol', $script:VmName, 'copyto') + $authArguments + @($guestScriptHostPath, $guestScriptPath)
        $script:Record.commands.copyto_guest_script = @('VBoxManage', '--nologo') + $copyScriptArguments
        $null = Invoke-GuestFileTransfer -Arguments $copyScriptArguments
        Write-RunRecord

        $normalStdoutHostPath = Join-Path $runDirectory 'normal-guestcontrol.stdout'
        $normalStderrHostPath = Join-Path $runDirectory 'normal-guestcontrol.stderr'
        $normalResultHostPath = Join-Path $runDirectory 'normal-result.json'
        foreach ($path in @($normalStdoutHostPath, $normalStderrHostPath, $normalResultHostPath)) {
            Assert-RunPath -Path $path
        }
        $normalScriptArguments = @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $guestScriptPath,
            '-Mode', 'normal', '-WorkDirectory', $guestWorkDirectory, '-Executable', $guestExePath
        )
        $normalGuestArguments = @(
            'guestcontrol', $script:VmName, 'run',
            '--exe=C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
        ) + $authArguments + @(
            '--wait-stdout', '--wait-stderr', '--timeout=300000', '--'
        ) + $normalScriptArguments
        $script:Record.commands.ui_normal_run = @('VBoxManage', '--nologo') + $normalGuestArguments
        $script:Record.test.arguments = $normalScriptArguments
        $script:Record.test.command = [ordered]@{
            executable = 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
            arguments = $normalScriptArguments
            guest_work_directory = $guestWorkDirectory
        }
        $normalRun = Start-VBoxBackground -Arguments $normalGuestArguments -StdoutPath $normalStdoutHostPath -StderrPath $normalStderrHostPath
        $normalProcess = $normalRun.Process
        $markerGuestPath = Join-Path $guestWorkDirectory 'uac-pending.marker'
        $markerSeen = Wait-ForGuestPath -GuestPath $markerGuestPath -TimeoutSeconds 120 -ProcessToWatch $normalProcess
        if ($markerSeen) {
            Start-Sleep -Seconds 2
            $uacPromptScreenshotPath = Join-Path $runDirectory 'uac-prompt.png'
            Assert-RunPath -Path $uacPromptScreenshotPath
            $screenshotArguments = @('controlvm', $script:VmName, 'screenshotpng', $uacPromptScreenshotPath)
            $script:Record.commands.uac_prompt_screenshot = @('VBoxManage', '--nologo') + $screenshotArguments
            $null = Invoke-VBox -Arguments $screenshotArguments
            if (Test-Path -LiteralPath $uacPromptScreenshotPath -PathType Leaf) {
                $screenshotItem = Get-Item -LiteralPath $uacPromptScreenshotPath
                $script:Record.ui.uac_prompt_screenshot = [ordered]@{
                    path = $uacPromptScreenshotPath
                    sha256 = (Get-FileHash -LiteralPath $uacPromptScreenshotPath -Algorithm SHA256).Hash.ToLowerInvariant()
                    length = $screenshotItem.Length
                }
            }
            $cancelKeyArguments = @('controlvm', $script:VmName, 'keyboardputscancode', '1c', '9c')
            $script:Record.commands.uac_cancel_key = @('VBoxManage', '--nologo') + $cancelKeyArguments
            $null = Invoke-VBox -Arguments $cancelKeyArguments
            $script:Record.ui.uac_cancel_key = $true
            Write-RunRecord
        }
        if (-not $normalProcess.WaitForExit(180000)) {
            try { $normalProcess.Kill() } catch { }
            throw 'Normal UI phase timed out in the guest.'
        }
        $normalProcess.WaitForExit()
        $normalStdout = $normalRun.StdoutTask.Result
        $normalStderr = $normalRun.StderrTask.Result
        [System.IO.File]::WriteAllText($normalStdoutHostPath, $normalStdout, $script:Utf8NoBom)
        [System.IO.File]::WriteAllText($normalStderrHostPath, $normalStderr, $script:Utf8NoBom)
        $normalExitCode = $normalProcess.ExitCode
        $script:Record.test.guestcontrol_exit_code = $normalExitCode
        $script:Record.test.stdout = $normalStdout
        $script:Record.test.stderr = $normalStderr
        $script:Record.ui['normal_control'] = [ordered]@{
            exit_code = $normalExitCode
            stdout = $normalStdout
            stderr = $normalStderr
            uac_cancel_marker_seen = $markerSeen
        }
        $copyFromNormalArguments = @('guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @((Join-Path $guestWorkDirectory 'normal-result.json'), $normalResultHostPath)
        $script:Record.commands.copyfrom_normal_result = @('VBoxManage', '--nologo') + $copyFromNormalArguments
        $normalResultCopied = $false
        try {
            $null = Invoke-GuestFileTransfer -Arguments $copyFromNormalArguments
            $normalResultCopied = $true
        } catch {
            if ($markerSeen) {
                throw "Normal UI phase did not produce normal-result.json (exit=$normalExitCode): $($_.Exception.Message)"
            }
        }
        $normalResult = $null
        if ($normalResultCopied) {
            $normalResult = ConvertFrom-Json -InputObject ([System.IO.File]::ReadAllText($normalResultHostPath, [System.Text.Encoding]::UTF8))
            $script:Record.ui.normal_launch = $normalResult
            Write-RunRecord
        }
        if (-not $markerSeen) {
            throw "Normal UI phase did not reach the UAC cancel marker (exit=$normalExitCode): $normalStderr"
        }
        if (-not [bool]$normalResult.passed -or $normalExitCode -ne 0) {
            throw "Normal UI phase failed: $(@($normalResult.failures) -join '; ')"
        }

        $elevatedStdoutHostPath = Join-Path $runDirectory 'elevated-guestcontrol.stdout'
        $elevatedStderrHostPath = Join-Path $runDirectory 'elevated-guestcontrol.stderr'
        $elevatedResultHostPath = Join-Path $runDirectory 'elevated-result.json'
        foreach ($path in @($elevatedStdoutHostPath, $elevatedStderrHostPath, $elevatedResultHostPath)) {
            Assert-RunPath -Path $path
        }
        $elevatedGuestArguments = @(
            'guestcontrol', $script:VmName, 'run',
            '--exe=C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
        ) + $authArguments + @(
            '--wait-stdout', '--wait-stderr', '--timeout=240000', '--',
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $guestScriptPath,
            '-Mode', 'elevate-request', '-WorkDirectory', $guestWorkDirectory, '-Executable', $guestExePath
        )
        $script:Record.commands.ui_elevated_trigger = @('VBoxManage', '--nologo') + $elevatedGuestArguments
        $elevatedRun = Start-VBoxBackground -Arguments $elevatedGuestArguments -StdoutPath $elevatedStdoutHostPath -StderrPath $elevatedStderrHostPath
        $elevatedProcess = $elevatedRun.Process
        $elevateMarkerGuestPath = Join-Path $guestWorkDirectory 'elev-request.marker'
        $elevateMarkerSeen = Wait-ForGuestPath -GuestPath $elevateMarkerGuestPath -TimeoutSeconds 60 -ProcessToWatch $elevatedProcess
        if ($elevateMarkerSeen) {
            Start-Sleep -Seconds 4
            $uacElevatedScreenshotPath = Join-Path $runDirectory 'uac-elevated.png'
            Assert-RunPath -Path $uacElevatedScreenshotPath
            $elevatedScreenshotArguments = @('controlvm', $script:VmName, 'screenshotpng', $uacElevatedScreenshotPath)
            $script:Record.commands.uac_elevated_screenshot = @('VBoxManage', '--nologo') + $elevatedScreenshotArguments
            $null = Invoke-VBox -Arguments $elevatedScreenshotArguments
            if (Test-Path -LiteralPath $uacElevatedScreenshotPath -PathType Leaf) {
                $elevatedScreenshotItem = Get-Item -LiteralPath $uacElevatedScreenshotPath
                $script:Record.ui.uac_elevated_screenshot = [ordered]@{
                    path = $uacElevatedScreenshotPath
                    sha256 = (Get-FileHash -LiteralPath $uacElevatedScreenshotPath -Algorithm SHA256).Hash.ToLowerInvariant()
                    length = $elevatedScreenshotItem.Length
                }
            }
            $approveKeyArguments = @('controlvm', $script:VmName, 'keyboardputscancode', '38', '15', '95', 'b8')
            $script:Record.commands.uac_approve_key = @('VBoxManage', '--nologo') + $approveKeyArguments
            $null = Invoke-VBox -Arguments $approveKeyArguments
            $script:Record.ui.uac_approve_key = $true
            Write-RunRecord
        }
        if (-not $elevatedProcess.WaitForExit(180000)) {
            try { $elevatedProcess.Kill() } catch { }
            throw 'Elevated-parent phase timed out in the guest.'
        }
        $elevatedProcess.WaitForExit()
        $elevatedStdout = $elevatedRun.StdoutTask.Result
        $elevatedStderr = $elevatedRun.StderrTask.Result
        [System.IO.File]::WriteAllText($elevatedStdoutHostPath, $elevatedStdout, $script:Utf8NoBom)
        [System.IO.File]::WriteAllText($elevatedStderrHostPath, $elevatedStderr, $script:Utf8NoBom)
        $elevatedExitCode = $elevatedProcess.ExitCode
        $script:Record.ui.elevated_trigger_exit_code = $elevatedExitCode
        $script:Record.ui['elevated_control'] = [ordered]@{
            exit_code = $elevatedExitCode
            stdout = $elevatedStdout
            stderr = $elevatedStderr
            elevate_request_marker_seen = $elevateMarkerSeen
        }
        if (-not $elevateMarkerSeen) {
            throw "Elevated-parent phase did not reach the UAC approval marker (exit=$elevatedExitCode): $elevatedStderr"
        }
        $copyFromElevatedArguments = @('guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @((Join-Path $guestWorkDirectory 'elevated-result.json'), $elevatedResultHostPath)
        $script:Record.commands.copyfrom_elevated_result = @('VBoxManage', '--nologo') + $copyFromElevatedArguments
        try {
            $null = Invoke-GuestFileTransfer -Arguments $copyFromElevatedArguments
        } catch {
            throw "Elevated-parent phase did not produce elevated-result.json (exit=$elevatedExitCode): $($_.Exception.Message)"
        }
        $elevatedResult = ConvertFrom-Json -InputObject ([System.IO.File]::ReadAllText($elevatedResultHostPath, [System.Text.Encoding]::UTF8))
        $script:Record.ui.elevated_parent = $elevatedResult
        $script:Record.test.exit_code = 0
        Write-RunRecord
        if (-not [bool]$elevatedResult.passed -or $elevatedExitCode -ne 0) {
            throw "Elevated-parent phase failed: $(@($elevatedResult.failures) -join '; ')"
        }
    } else {
    $buildArguments = @('test', '--locked', '-p', 'optimi-windows', '--test', $parameters.Test, '--no-run', '--message-format=json')
    $script:Record.build.command = [ordered]@{
        executable = $cargoCommand.Source
        arguments = $buildArguments
        working_directory = $repoRoot
        environment = [ordered]@{ RUSTFLAGS = '-C target-feature=+crt-static'; CARGO_HOME = $cargoHome; CARGO_TARGET_DIR = $cargoTarget }
    }
    $buildStdoutPath = Join-Path $runDirectory 'cargo.stdout'
    $buildStderrPath = Join-Path $runDirectory 'cargo.stderr'
    Assert-RunPath -Path $buildStdoutPath
    Assert-RunPath -Path $buildStderrPath
    $environmentNames = @('CARGO_HOME', 'CARGO_TARGET_DIR', 'RUSTFLAGS', 'TEMP', 'TMP', 'TMPDIR')
    $previousEnvironment = @{}
    foreach ($name in $environmentNames) {
        $previousEnvironment[$name] = [System.Environment]::GetEnvironmentVariable($name, 'Process')
    }
    try {
        [System.Environment]::SetEnvironmentVariable('CARGO_HOME', $cargoHome, 'Process')
        [System.Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $cargoTarget, 'Process')
        [System.Environment]::SetEnvironmentVariable('RUSTFLAGS', '-C target-feature=+crt-static', 'Process')
        [System.Environment]::SetEnvironmentVariable('TEMP', $tempDirectory, 'Process')
        [System.Environment]::SetEnvironmentVariable('TMP', $tempDirectory, 'Process')
        [System.Environment]::SetEnvironmentVariable('TMPDIR', $tempDirectory, 'Process')
        $buildProcess = Start-Process -FilePath $cargoCommand.Source -ArgumentList $buildArguments -WorkingDirectory $repoRoot -NoNewWindow -Wait -PassThru -RedirectStandardOutput $buildStdoutPath -RedirectStandardError $buildStderrPath
    } finally {
        foreach ($name in $environmentNames) {
            [System.Environment]::SetEnvironmentVariable($name, $previousEnvironment[$name], 'Process')
        }
    }
    $script:Record.build.exit_code = $buildProcess.ExitCode
    $script:Record.build.stdout = [System.IO.File]::ReadAllText($buildStdoutPath, [System.Text.Encoding]::UTF8)
    $script:Record.build.stderr = [System.IO.File]::ReadAllText($buildStderrPath, [System.Text.Encoding]::UTF8)
    Write-RunRecord
    if ($buildProcess.ExitCode -ne 0) {
        throw "Cargo test binary build failed with exit code $($buildProcess.ExitCode)."
    }

    $artifactPaths = @()
    foreach ($line in ($script:Record.build.stdout -split '\r?\n')) {
        if ([string]::IsNullOrWhiteSpace($line)) {
            continue
        }
        try {
            $message = ConvertFrom-Json -InputObject $line -ErrorAction Stop
        } catch {
            continue
        }
        if ($message.reason -eq 'compiler-artifact' -and $message.target.name -eq $parameters.Test -and $message.target.test -eq $true -and $message.executable) {
            $artifactPaths += [string]$message.executable
        }
    }
    $uniqueArtifacts = @($artifactPaths | Select-Object -Unique)
    if ($uniqueArtifacts.Count -ne 1) {
        throw "Expected one compiled test executable for '$($parameters.Test)', found $($uniqueArtifacts.Count)."
    }
    $artifactPath = [System.IO.Path]::GetFullPath($uniqueArtifacts[0])
    if (-not (Test-Path -LiteralPath $artifactPath -PathType Leaf)) {
        throw "Cargo reported a missing test executable: $artifactPath"
    }
    Assert-RunPath -Path $artifactPath
    $script:Record.build.artifact = $artifactPath

    $guestWorkDirectory = [System.IO.Path]::Combine('C:\vmtest', $runId)
    $guestBinaryPath = Join-Path $guestWorkDirectory ($parameters.Test + '.exe')
    $guestWrapperPath = Join-Path $guestWorkDirectory 'run-test.cmd'
    $guestWrapperCommand = '"' + $guestWrapperPath + '"'
    $guestStdoutPath = Join-Path $guestWorkDirectory 'test.stdout'
    $guestStderrPath = Join-Path $guestWorkDirectory 'test.stderr'
    $guestExitCodePath = Join-Path $guestWorkDirectory 'test.exit-code'
    $guestElevatedIntegrityPath = Join-Path $guestWorkDirectory 'elevated-integrity-groups.txt'
    $guestTriggerPath = Join-Path $guestWorkDirectory 'elevate-write.ps1'
    $guestElevatedMarkerPath = Join-Path $guestWorkDirectory 'elevated-write-trigger.marker'
    $hostWrapperPath = Join-Path $runDirectory 'run-test.cmd'
    $hostStdoutPath = Join-Path $runDirectory 'test.stdout'
    $hostStderrPath = Join-Path $runDirectory 'test.stderr'
    $hostExitCodePath = Join-Path $runDirectory 'test.exit-code'
    $hostElevatedIntegrityPath = Join-Path $runDirectory 'elevated-integrity-groups.txt'
    $hostTriggerPath = Join-Path $runDirectory 'elevate-write.ps1'
    $hostTriggerStdoutPath = Join-Path $runDirectory 'elevated-write-trigger.stdout'
    $hostTriggerStderrPath = Join-Path $runDirectory 'elevated-write-trigger.stderr'
    $hostUacScreenshotPath = Join-Path $runDirectory 'uac-write-prompt.png'
    foreach ($path in @($hostWrapperPath, $hostStdoutPath, $hostStderrPath, $hostExitCodePath, $hostElevatedIntegrityPath, $hostTriggerPath, $hostTriggerStdoutPath, $hostTriggerStderrPath, $hostUacScreenshotPath)) {
        Assert-RunPath -Path $path
    }

    $makeGuestDirectoryArguments = @('guestcontrol', $script:VmName, 'mkdir', '--parents', "--username=$script:GuestUserName", "--passwordfile=$script:GuestPasswordFile")
    if ($script:GuestDomain) {
        $makeGuestDirectoryArguments += "--domain=$script:GuestDomain"
    }
    $makeGuestDirectoryArguments += $guestWorkDirectory
    $null = Invoke-GuestFileTransfer -Arguments $makeGuestDirectoryArguments

    $copyToBinaryArguments = @('guestcontrol', $script:VmName, 'copyto', "--username=$script:GuestUserName", "--passwordfile=$script:GuestPasswordFile")
    if ($script:GuestDomain) {
        $copyToBinaryArguments += "--domain=$script:GuestDomain"
    }
    $copyToBinaryArguments += @($artifactPath, $guestBinaryPath)
    $script:Record.commands.copyto_binary = @('VBoxManage', '--nologo') + $copyToBinaryArguments
    $null = Invoke-GuestFileTransfer -Arguments $copyToBinaryArguments

    $gateValue = $script:WriteGateValue
    $writeGateLine = if ($null -eq $gateValue) { 'set "OPTIMI_VM_WRITE_TEST="' } else { ('set "OPTIMI_VM_WRITE_TEST={0}"' -f $gateValue) }
    $wrapperLines = @(
        '@echo off'
        'setlocal'
        $writeGateLine
    )
    if ($elevatedWrite) {
        $wrapperLines += ('"C:\Windows\System32\whoami.exe" /groups > "{0}"' -f $guestElevatedIntegrityPath)
    }
    $wrapperLines += @(
        ('"{0}" --ignored --nocapture --test-threads=1 1>"{1}" 2>"{2}"' -f $guestBinaryPath, $guestStdoutPath, $guestStderrPath)
        'set "testExit=%ERRORLEVEL%"'
        ('>"{0}" echo %testExit%' -f $guestExitCodePath)
        'exit /b %testExit%'
    )
    $wrapperText = [string]::Join("`r`n", $wrapperLines) + "`r`n"
    [System.IO.File]::WriteAllText($hostWrapperPath, $wrapperText, [System.Text.Encoding]::ASCII)
    $copyToWrapperArguments = @('guestcontrol', $script:VmName, 'copyto', "--username=$script:GuestUserName", "--passwordfile=$script:GuestPasswordFile")
    if ($script:GuestDomain) {
        $copyToWrapperArguments += "--domain=$script:GuestDomain"
    }
    $copyToWrapperArguments += @($hostWrapperPath, $guestWrapperPath)
    $script:Record.commands.copyto_wrapper = @('VBoxManage', '--nologo') + $copyToWrapperArguments
    $null = Invoke-GuestFileTransfer -Arguments $copyToWrapperArguments

    $authArguments = Get-GuestAuthArguments
    $testArguments = @('--ignored', '--nocapture', '--test-threads=1')
    if ($elevatedWrite) {
        $triggerScriptText = @'
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('trigger', 'consent-baseline', 'poll-consent', 'verify-consent')]
    [string]$Mode,
    [string]$Launcher = '',
    [string]$WorkDirectory = '',
    [int]$ExpectedPid = 0,
    [string]$ExpectedStartTime = ''
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($WorkDirectory)) { $WorkDirectory = $PSScriptRoot }
function Get-ConsentStartTimeUtcText {
    param([System.Diagnostics.Process]$Process)
    try {
        return $Process.StartTime.ToUniversalTime().ToString('o', [System.Globalization.CultureInfo]::InvariantCulture)
    } catch { }
    try {
        $cimProcesses = @(Get-CimInstance -ClassName Win32_Process -Filter ("Name='consent.exe' AND ProcessId={0}" -f $Process.Id) -ErrorAction Stop)
        if ($cimProcesses.Count -eq 1 -and $null -ne $cimProcesses[0].CreationDate) {
            return ([System.DateTime]$cimProcesses[0].CreationDate).ToUniversalTime().ToString('o', [System.Globalization.CultureInfo]::InvariantCulture)
        }
    } catch { }
    return $null
}
if ($Mode -eq 'consent-baseline') {
    $consentProcesses = @(Get-Process -Name 'consent' -ErrorAction SilentlyContinue)
    if ($consentProcesses.Count -eq 0) {
        Write-Output 'consent-absent'
        exit 0
    }
    $details = @($consentProcesses | ForEach-Object {
        $processStart = Get-ConsentStartTimeUtcText -Process $_
        if ($null -eq $processStart) { $processStart = 'unknown' }
        "pid=$($_.Id) start_utc=$processStart"
    })
    Write-Output ('consent-present ' + ($details -join ';'))
    exit 0
}
if ($Mode -eq 'poll-consent') {
    $launchStartPath = Join-Path $WorkDirectory 'elevated-write-trigger.launch-start'
    if (-not (Test-Path -LiteralPath $launchStartPath -PathType Leaf)) {
        Write-Output 'launch-pending'
        exit 0
    }
    $launchStartText = [System.IO.File]::ReadAllText($launchStartPath, [System.Text.Encoding]::UTF8).Trim()
    try {
        $launchStartedAt = [System.DateTimeOffset]::Parse($launchStartText, [System.Globalization.CultureInfo]::InvariantCulture)
    } catch {
        Write-Output 'consent-launch-unreadable'
        exit 0
    }
    $consentProcesses = @(Get-Process -Name 'consent' -ErrorAction SilentlyContinue)
    if ($consentProcesses.Count -eq 0) {
        Write-Output 'consent-absent'
        exit 0
    }
    if ($consentProcesses.Count -gt 1) {
        Write-Output "consent-ambiguous count=$($consentProcesses.Count)"
        exit 0
    }
    $consentProcess = $consentProcesses[0]
    $consentStartText = Get-ConsentStartTimeUtcText -Process $consentProcess
    if ($null -eq $consentStartText) {
        Write-Output "consent-unverifiable pid=$($consentProcess.Id)"
        exit 0
    }
    try {
        $consentStartedAt = [System.DateTimeOffset]::Parse($consentStartText, [System.Globalization.CultureInfo]::InvariantCulture)
    } catch {
        Write-Output "consent-unverifiable pid=$($consentProcess.Id)"
        exit 0
    }
    if ($consentStartedAt.UtcDateTime -le $launchStartedAt.UtcDateTime) {
        Write-Output "consent-unrelated pid=$($consentProcess.Id) start_utc=$consentStartText launch_start_utc=$launchStartText"
        exit 0
    }
    Write-Output "consent-bound pid=$($consentProcess.Id) start_utc=$consentStartText launch_start_utc=$launchStartText"
    exit 0
}
if ($Mode -eq 'verify-consent') {
    if ($ExpectedPid -le 0 -or [string]::IsNullOrWhiteSpace($ExpectedStartTime)) {
        Write-Output 'consent-verify-invalid'
        exit 0
    }
    $expectedStartValue = $null
    try {
        $expectedStartValue = [System.DateTimeOffset]::Parse($ExpectedStartTime, [System.Globalization.CultureInfo]::InvariantCulture)
    } catch {
        Write-Output 'consent-verify-invalid'
        exit 0
    }
    $consentProcesses = @(Get-Process -Name 'consent' -ErrorAction SilentlyContinue)
    if ($consentProcesses.Count -eq 0) {
        Write-Output 'consent-missing'
        exit 0
    }
    if ($consentProcesses.Count -ne 1) {
        Write-Output "consent-count-mismatch count=$($consentProcesses.Count)"
        exit 0
    }
    $consentProcess = $consentProcesses[0]
    $consentStartText = Get-ConsentStartTimeUtcText -Process $consentProcess
    if ($null -eq $consentStartText) {
        Write-Output "consent-unverifiable pid=$($consentProcess.Id)"
        exit 0
    }
    try {
        $consentStartedAt = [System.DateTimeOffset]::Parse($consentStartText, [System.Globalization.CultureInfo]::InvariantCulture)
    } catch {
        Write-Output "consent-unverifiable pid=$($consentProcess.Id)"
        exit 0
    }
    if ($consentProcess.Id -eq $ExpectedPid -and $consentStartedAt.UtcDateTime.Equals($expectedStartValue.UtcDateTime)) {
        Write-Output "consent-verified pid=$($consentProcess.Id) start_utc=$consentStartText"
    } else {
        Write-Output "consent-mismatch pid=$($consentProcess.Id) start_utc=$consentStartText"
    }
    exit 0
}
if ([string]::IsNullOrWhiteSpace($Launcher)) { throw 'Launcher is required.' }
$utf8 = New-Object System.Text.UTF8Encoding($false)
$marker = Join-Path $WorkDirectory 'elevated-write-trigger.marker'
[System.IO.File]::WriteAllText($marker, (Get-Date).ToUniversalTime().ToString('o'), $utf8)
$launchStart = Join-Path $WorkDirectory 'elevated-write-trigger.launch-start'
[System.IO.File]::WriteAllText($launchStart, [System.DateTimeOffset]::UtcNow.ToString('o', [System.Globalization.CultureInfo]::InvariantCulture), $utf8)
Write-Output 'elevated-write-trigger: requesting UAC approval'
$process = Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\cmd.exe') -ArgumentList @('/d', '/v:off', '/c', ('"' + $Launcher + '"')) -Verb RunAs -PassThru -Wait
if ($null -eq $process) {
    Write-Output 'elevated-write-trigger: elevated process handle was null'
    exit 3
}
Write-Output "elevated-write-trigger: elevated exit=$($process.ExitCode)"
exit $process.ExitCode
'@
        [System.IO.File]::WriteAllText($hostTriggerPath, $triggerScriptText, [System.Text.Encoding]::ASCII)
        $copyToTriggerArguments = @('guestcontrol', $script:VmName, 'copyto') + $authArguments + @($hostTriggerPath, $guestTriggerPath)
        $script:Record.commands.copyto_elevated_trigger = @('VBoxManage', '--nologo') + $copyToTriggerArguments
        $null = Invoke-GuestFileTransfer -Arguments $copyToTriggerArguments

        $triggerScriptArguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $guestTriggerPath, '-Mode', 'trigger', '-Launcher', $guestWrapperPath, '-WorkDirectory', $guestWorkDirectory)
        $triggerGuestArguments = @(
            'guestcontrol', $script:VmName, 'run',
            '--exe=C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
        ) + $authArguments + @(
            '--wait-stdout', '--wait-stderr', '--timeout=900000', '--'
        ) + $triggerScriptArguments
        $script:Record.commands.write_elevated_trigger = @('VBoxManage', '--nologo') + $triggerGuestArguments
        $script:Record.commands.test = @('VBoxManage', '--nologo') + $triggerGuestArguments
        $script:Record.test.command = [ordered]@{
            executable = 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
            arguments = $triggerScriptArguments
            elevated = $true
            trigger = $guestTriggerPath
            launcher = $guestWrapperPath
            test_executable = $guestBinaryPath
            test_arguments = $testArguments
            wrapper = $guestWrapperPath
            environment = [ordered]@{ OPTIMI_VM_WRITE_TEST = $gateValue }
        }
        $script:Record.test.elevated = [ordered]@{
            launcher = $guestWrapperPath
            trigger = $guestTriggerPath
            trigger_marker_seen = $false
            consent_baseline_absent = $false
            consent_baseline_probe = $null
            consent_process_seen = $false
            consent_pid = $null
            consent_start_time_utc = $null
            launch_started_at_utc = $null
            consent_seen_after_launch = $false
            consent_reverified_before_approval = $false
            consent_verification_probe = $null
            uac_prompt_screenshot = $null
            uac_approve_key = $false
            trigger_exit_code = $null
            trigger_stdout = $null
            trigger_stderr = $null
            integrity_groups_file = $null
        }
        Write-RunRecord

        $baselineProbeArguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $guestTriggerPath, '-Mode', 'consent-baseline')
        $baselineProbe = Invoke-GuestProcess -Executable $script:Record.test.command.executable -Arguments $baselineProbeArguments -TimeoutMilliseconds 30000 -HostTimeoutMilliseconds 40000 -AllowFailure
        $baselineProbeText = $baselineProbe.Output.Trim()
        $script:Record.test.elevated.consent_baseline_probe = $baselineProbeText
        $baselineAbsent = ($baselineProbe.ExitCode -eq 0) -and ($baselineProbeText -match '(?m)^consent-absent\s*$')
        if (-not $baselineAbsent) {
            Write-RunRecord
            throw "Refusing to approve UAC: consent.exe was not confirmed absent before launching the elevated windows_write trigger (probe exit=$($baselineProbe.ExitCode)): $baselineProbeText"
        }
        $script:Record.test.elevated.consent_baseline_absent = $true
        Write-RunRecord

        $triggerRun = Start-VBoxBackground -Arguments $triggerGuestArguments -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
        $triggerProcess = $triggerRun.Process
        $elevatedMarkerSeen = $false
        try {
            $elevatedMarkerSeen = Wait-ForGuestPath -GuestPath $guestElevatedMarkerPath -TimeoutSeconds 60 -ProcessToWatch $triggerProcess -HostTimeoutMilliseconds 40000
        } catch {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw
        }
        $script:Record.test.elevated.trigger_marker_seen = $elevatedMarkerSeen
        Write-RunRecord
        if (-not $elevatedMarkerSeen) {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw "Elevated windows_write trigger did not start in the guest (exit=$($triggerStopResult.ExitCode)). stdout: $($triggerStopResult.Stdout) stderr: $($triggerStopResult.Stderr)"
        }

        $consentPoll = $null
        try {
            $consentPoll = Wait-ForGuestConsent -GuestScriptPath $guestTriggerPath -TimeoutSeconds 90 -ProcessToWatch $triggerProcess
        } catch {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw
        }
        if (-not $consentPoll.Seen) {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            if ($consentPoll.BindingFailed) {
                $script:Record.test.elevated.consent_verification_probe = $consentPoll.LastProbe
            }
            Write-RunRecord
            $reason = if ($consentPoll.TriggerExited) { 'the elevated trigger exited before consent.exe appeared' } elseif ($consentPoll.BindingFailed) { 'consent.exe could not be bound to this launch' } else { 'consent.exe did not appear within 90 seconds' }
            throw "Elevated windows_write launch failed: $reason (last probe: $($consentPoll.LastProbe)). stdout: $($triggerStopResult.Stdout) stderr: $($triggerStopResult.Stderr)"
        }
        $script:Record.test.elevated.consent_process_seen = $true
        $script:Record.test.elevated.consent_pid = $consentPoll.Pid
        $script:Record.test.elevated.consent_start_time_utc = $consentPoll.StartTimeUtc
        $script:Record.test.elevated.launch_started_at_utc = $consentPoll.LaunchStartUtc
        $script:Record.test.elevated.consent_seen_after_launch = $true
        Write-RunRecord

        Start-Sleep -Seconds 2
        $screenshotArguments = @('controlvm', $script:VmName, 'screenshotpng', $hostUacScreenshotPath)
        $script:Record.commands.write_uac_prompt_screenshot = @('VBoxManage', '--nologo') + $screenshotArguments
        $screenshotResult = $null
        try {
            $screenshotResult = Invoke-VBoxBounded -Arguments $screenshotArguments -TimeoutMilliseconds 30000
        } catch {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw
        }
        if ($screenshotResult.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $hostUacScreenshotPath -PathType Leaf)) {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw "Failed to capture the UAC prompt screenshot before approving the elevated windows_write launch (exit=$($screenshotResult.ExitCode)): $($screenshotResult.Output)"
        }
        $screenshotItem = Get-Item -LiteralPath $hostUacScreenshotPath
        $script:Record.test.elevated.uac_prompt_screenshot = [ordered]@{
            path = $hostUacScreenshotPath
            sha256 = (Get-FileHash -LiteralPath $hostUacScreenshotPath -Algorithm SHA256).Hash.ToLowerInvariant()
            length = $screenshotItem.Length
        }

        $verifyConsentArguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $guestTriggerPath, '-Mode', 'verify-consent', '-ExpectedPid', [string]$consentPoll.Pid, '-ExpectedStartTime', $consentPoll.StartTimeUtc)
        $verifyConsentProbe = $null
        try {
            $verifyConsentProbe = Invoke-GuestProcess -Executable $script:Record.test.command.executable -Arguments $verifyConsentArguments -TimeoutMilliseconds 30000 -HostTimeoutMilliseconds 40000 -AllowFailure
        } catch {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw
        }
        $verifyConsentOutput = $verifyConsentProbe.Output.Trim()
        $script:Record.test.elevated.consent_verification_probe = $verifyConsentOutput
        $verifiedMatch = [System.Text.RegularExpressions.Regex]::Match($verifyConsentProbe.Output, 'consent-verified\s+pid=(?<pid>\d+)\s+start_utc=(?<start>\S+)')
        $verifiedConsentValid = $false
        if ($verifyConsentProbe.ExitCode -eq 0 -and $verifiedMatch.Success) {
            $verifiedPid = [int]$verifiedMatch.Groups['pid'].Value
            $verifiedConsentValid = ($verifiedPid -eq $consentPoll.Pid) -and ($verifiedMatch.Groups['start'].Value -ceq $consentPoll.StartTimeUtc)
        }
        if (-not $verifiedConsentValid) {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw "Refusing to approve UAC: consent.exe PID $($consentPoll.Pid) was not re-verified immediately before approval (probe exit=$($verifyConsentProbe.ExitCode)): $verifyConsentOutput"
        }
        $script:Record.test.elevated.consent_reverified_before_approval = $true
        Write-RunRecord

        $approveKeyArguments = @('controlvm', $script:VmName, 'keyboardputscancode', '38', '15', '95', 'b8')
        $script:Record.commands.write_uac_approve_key = @('VBoxManage', '--nologo') + $approveKeyArguments
        $approveResult = $null
        try {
            $approveResult = Invoke-VBoxBounded -Arguments $approveKeyArguments -TimeoutMilliseconds 30000
        } catch {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw
        }
        if ($approveResult.ExitCode -ne 0) {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw "Failed to approve the UAC prompt for the elevated windows_write launch (exit=$($approveResult.ExitCode)): $($approveResult.Output)"
        }
        $script:Record.test.elevated.uac_approve_key = $true
        Write-RunRecord

        if (-not $triggerProcess.WaitForExit(900000)) {
            $triggerStopResult = Stop-VBoxBackgroundForRecord -Run $triggerRun -StdoutPath $hostTriggerStdoutPath -StderrPath $hostTriggerStderrPath
            Set-ElevatedTriggerResult -Result $triggerStopResult
            Write-RunRecord
            throw "Elevated windows_write phase timed out in the guest (stop exit=$($triggerStopResult.ExitCode)). stdout: $($triggerStopResult.Stdout) stderr: $($triggerStopResult.Stderr)"
        }
        $triggerProcess.WaitForExit()
        $triggerStdout = $triggerRun.StdoutTask.Result
        $triggerStderr = $triggerRun.StderrTask.Result
        [System.IO.File]::WriteAllText($hostTriggerStdoutPath, $triggerStdout, $script:Utf8NoBom)
        [System.IO.File]::WriteAllText($hostTriggerStderrPath, $triggerStderr, $script:Utf8NoBom)
        $triggerExitCode = $triggerProcess.ExitCode
        $triggerOutput = $triggerStdout
        if (-not [string]::IsNullOrEmpty($triggerStderr)) {
            if (-not [string]::IsNullOrEmpty($triggerOutput)) {
                $triggerOutput += [System.Environment]::NewLine
            }
            $triggerOutput += $triggerStderr
        }
        $script:Record.test.elevated.trigger_exit_code = $triggerExitCode
        $script:Record.test.elevated.trigger_stdout = $triggerStdout
        $script:Record.test.elevated.trigger_stderr = $triggerStderr
        $script:Record.test.guestcontrol_exit_code = $triggerExitCode
        $script:Record.test.guestcontrol_output = $triggerOutput
        Write-RunRecord

        $copyFromIntegrityArguments = @('guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestElevatedIntegrityPath, $hostElevatedIntegrityPath)
        $script:Record.commands.copyfrom_elevated_integrity_groups = @('VBoxManage', '--nologo') + $copyFromIntegrityArguments
        try {
            $null = Invoke-GuestFileTransfer -Arguments $copyFromIntegrityArguments
        } catch {
            throw "Elevated windows_write launch did not produce elevated integrity evidence (trigger exit=$triggerExitCode): $($_.Exception.Message)"
        }
        $elevatedIntegrityGroups = [System.IO.File]::ReadAllText($hostElevatedIntegrityPath, [System.Text.Encoding]::UTF8)
        $script:Record.guest.elevated_integrity_groups = $elevatedIntegrityGroups
        $script:Record.test.elevated.integrity_groups_file = $hostElevatedIntegrityPath
        Write-RunRecord
        if ($elevatedIntegrityGroups -notmatch 'S-1-16-12288') {
            throw 'Elevated windows_write launch did not produce a high-integrity token; S-1-16-12288 was not present in whoami /groups.'
        }
    } else {
        $script:Record.test.command = [ordered]@{
            executable = 'C:\Windows\System32\cmd.exe'
            arguments = @('/d', '/v:off', '/c', $guestWrapperCommand)
            test_executable = $guestBinaryPath
            test_arguments = $testArguments
            wrapper = $guestWrapperPath
            environment = [ordered]@{ OPTIMI_VM_WRITE_TEST = $gateValue }
        }
        $testGuestArguments = @(
            'guestcontrol', $script:VmName, 'run',
            '--exe=C:\Windows\System32\cmd.exe',
            "--username=$script:GuestUserName",
            "--passwordfile=$script:GuestPasswordFile",
            '--wait-stdout', '--wait-stderr', '--timeout=900000'
        )
        if ($script:GuestDomain) {
            $testGuestArguments += "--domain=$script:GuestDomain"
        }
        $testGuestArguments += @('--', '/d', '/v:off', '/c', $guestWrapperCommand)
        $script:Record.commands.test = @('VBoxManage') + @('--nologo') + $testGuestArguments
        $testRunResult = Invoke-VBox -Arguments $testGuestArguments
        $script:Record.test.guestcontrol_exit_code = $testRunResult.ExitCode
        $script:Record.test.guestcontrol_output = $testRunResult.Output
        Write-RunRecord
    }
    $script:Record.commands.copyfrom_stdout = @('VBoxManage', '--nologo', 'guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestStdoutPath, $hostStdoutPath)
    $copyFromStdoutArguments = @('guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestStdoutPath, $hostStdoutPath)
    $null = Invoke-GuestFileTransfer -Arguments $copyFromStdoutArguments
    $script:Record.commands.copyfrom_stderr = @('VBoxManage', '--nologo', 'guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestStderrPath, $hostStderrPath)
    $copyFromStderrArguments = @('guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestStderrPath, $hostStderrPath)
    $null = Invoke-GuestFileTransfer -Arguments $copyFromStderrArguments
    $script:Record.commands.copyfrom_exit_code = @('VBoxManage', '--nologo', 'guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestExitCodePath, $hostExitCodePath)
    $copyFromExitCodeArguments = @('guestcontrol', $script:VmName, 'copyfrom') + $authArguments + @($guestExitCodePath, $hostExitCodePath)
    $null = Invoke-GuestFileTransfer -Arguments $copyFromExitCodeArguments
    $script:Record.test.stdout = [System.IO.File]::ReadAllText($hostStdoutPath, [System.Text.Encoding]::UTF8)
    $script:Record.test.stderr = [System.IO.File]::ReadAllText($hostStderrPath, [System.Text.Encoding]::UTF8)
    $exitCodeText = [System.IO.File]::ReadAllText($hostExitCodePath, [System.Text.Encoding]::UTF8).Trim()
    if ($exitCodeText -notmatch '^-?\d+$') {
        throw "Guest test exit code was not an integer: '$exitCodeText'."
    }
    $script:Record.test.exit_code = [int]$exitCodeText
    }
    Write-RunRecord
} catch {
    $operationError = $_.Exception.Message
    $script:Record.errors += $operationError
} finally {
    if ($null -ne $targetSnapshot -and $snapshotRestoreRequired) {
        try {
            $null = Stop-VMForSnapshotRestore -Phase after_run
            Assert-VMIsPoweredOff
            $restoreAfter = @('snapshot', $script:VmName, 'restore', $targetSnapshot.UUID)
            $script:Record.commands.restore_after = @('VBoxManage', '--nologo') + $restoreAfter
            $null = Invoke-VBoxChecked -Arguments $restoreAfter
            $verifiedAfter = Assert-CurrentSnapshot -ExpectedSnapshot $targetSnapshot
            $script:Record.snapshot.current_after = [ordered]@{
                name = $verifiedAfter.CurrentSnapshotName
                uuid = $verifiedAfter.CurrentSnapshotUUID
            }
            $script:Record.snapshot.verified_after_run = $true
            $script:Record.snapshot.verified_after_run_at_utc = [System.DateTimeOffset]::UtcNow.ToString('o')
            $script:Record.restoration.after_run = 'verified'
            $script:Record.restoration.verified_after_run = $true
        } catch {
            $restorationError = $_.Exception.Message
            $script:Record.restoration.after_run = 'failed'
            $script:Record.errors += "Final snapshot restore failed: $restorationError"
        }
    } elseif ($null -ne $targetSnapshot) {
        $script:Record.restoration.before_run = 'not-required'
        $script:Record.restoration.after_run = 'not-required'
    } else {
        $script:Record.restoration.after_run = 'not-attempted'
    }
    if ($operationError -or $restorationError -or $null -eq $script:Record.test.exit_code) {
        $script:Record.outcome = 'failed'
    } elseif ($script:Record.test.exit_code -eq 0) {
        $script:Record.outcome = 'passed'
    } else {
        $script:Record.outcome = 'test_failed'
    }
    $script:Record.finished_at_utc = [System.DateTimeOffset]::UtcNow.ToString('o')
    try {
        Write-RunRecord
    } catch {
        $recordError = $_.Exception.Message
    }
}

if ($operationError) {
    [Console]::Error.WriteLine("Run failed: $operationError")
}
if ($restorationError) {
    [Console]::Error.WriteLine("Snapshot restoration failed; the VM may remain unrestored: $restorationError")
}
if ($recordError) {
    [Console]::Error.WriteLine("Run record could not be updated: $recordError")
}
[Console]::Out.WriteLine("Record: $recordPath")
if ($operationError -or $restorationError -or $recordError) {
    exit 1
}
if ($script:Record.test.exit_code -ne 0) {
    [Console]::Error.WriteLine("Test '$($parameters.Test)' failed with exit code $($script:Record.test.exit_code).")
    exit [int]$script:Record.test.exit_code
}
[Console]::Out.WriteLine("Test '$($parameters.Test)' passed and snapshot '$($targetSnapshot.Name)' was restored.")
exit 0
