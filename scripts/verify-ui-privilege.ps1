param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('normal', 'elevate-request', 'elevated-child')]
    [string]$Mode,
    [string]$WorkDirectory = '',
    [string]$Executable = ''
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($WorkDirectory)) {
    $WorkDirectory = $PSScriptRoot
}
if ([string]::IsNullOrWhiteSpace($Executable)) {
    $Executable = Join-Path $WorkDirectory 'optimi-ez.exe'
}

$script:Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class WinInfo
{
    public long Hwnd;
    public string ClassName;
    public string Title;
    public bool Visible;
    public List<string> Children;
}

public static class UiPrivilegeProbe
{
    public delegate bool EnumDelegate(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumDelegate callback, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumChildWindows(IntPtr parent, EnumDelegate callback, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetWindowText(IntPtr hWnd, StringBuilder text, int maxCount);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetClassName(IntPtr hWnd, StringBuilder text, int maxCount);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool PostMessage(IntPtr hWnd, uint message, IntPtr wParam, IntPtr lParam);

    private static string ReadText(IntPtr hWnd, bool className)
    {
        StringBuilder builder = new StringBuilder(2048);
        if (className)
        {
            GetClassName(hWnd, builder, builder.Capacity);
        }
        else
        {
            GetWindowText(hWnd, builder, builder.Capacity);
        }
        return builder.ToString();
    }

    public static List<WinInfo> Windows(int pid)
    {
        List<WinInfo> result = new List<WinInfo>();
        EnumWindows(delegate(IntPtr hWnd, IntPtr lParam)
        {
            uint windowPid;
            GetWindowThreadProcessId(hWnd, out windowPid);
            if ((int)windowPid != pid)
            {
                return true;
            }
            WinInfo info = new WinInfo();
            info.Hwnd = hWnd.ToInt64();
            info.ClassName = ReadText(hWnd, true);
            info.Title = ReadText(hWnd, false);
            info.Visible = IsWindowVisible(hWnd);
            info.Children = new List<string>();
            EnumChildWindows(hWnd, delegate(IntPtr child, IntPtr childParam)
            {
                string text = ReadText(child, false);
                if (!String.IsNullOrWhiteSpace(text))
                {
                    info.Children.Add(text.Trim());
                }
                return true;
            }, IntPtr.Zero);
            result.Add(info);
            return true;
        }, IntPtr.Zero);
        return result;
    }

    public static bool Post(long hwnd, uint message, long wParam, long lParam)
    {
        return PostMessage(new IntPtr(hwnd), message, new IntPtr(wParam), new IntPtr(lParam));
    }

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool OpenProcessToken(IntPtr processHandle, uint desiredAccess, out IntPtr tokenHandle);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint desiredAccess, bool inheritHandle, int processId);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr handle);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool GetTokenInformation(IntPtr tokenHandle, int tokenInformationClass, IntPtr tokenInformation, int tokenInformationLength, out int returnLength);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool ConvertSidToStringSid(IntPtr sid, out string sidString);

    public static string IntegritySid(int pid)
    {
        IntPtr handle = OpenProcess(0x1000, false, pid);
        if (handle == IntPtr.Zero)
        {
            return "error:" + Marshal.GetLastWin32Error();
        }
        try
        {
            IntPtr token;
            if (!OpenProcessToken(handle, 0x0008, out token))
            {
                return "error:" + Marshal.GetLastWin32Error();
            }
            try
            {
                int length;
                GetTokenInformation(token, 25, IntPtr.Zero, 0, out length);
                if (length == 0)
                {
                    return "error:" + Marshal.GetLastWin32Error();
                }
                IntPtr buffer = Marshal.AllocHGlobal(length);
                try
                {
                    if (!GetTokenInformation(token, 25, buffer, length, out length))
                    {
                        return "error:" + Marshal.GetLastWin32Error();
                    }
                    IntPtr sid = Marshal.ReadIntPtr(buffer);
                    string sidString;
                    if (!ConvertSidToStringSid(sid, out sidString))
                    {
                        return "error:" + Marshal.GetLastWin32Error();
                    }
                    return sidString;
                }
                finally
                {
                    Marshal.FreeHGlobal(buffer);
                }
            }
            finally
            {
                CloseHandle(token);
            }
        }
        finally
        {
            CloseHandle(handle);
        }
    }

    public static string Elevation(int pid)
    {
        IntPtr handle = OpenProcess(0x1000, false, pid);
        if (handle == IntPtr.Zero)
        {
            return "error:" + Marshal.GetLastWin32Error();
        }
        try
        {
            IntPtr token;
            if (!OpenProcessToken(handle, 0x0008, out token))
            {
                return "error:" + Marshal.GetLastWin32Error();
            }
            try
            {
                IntPtr buffer = Marshal.AllocHGlobal(4);
                try
                {
                    int length;
                    if (!GetTokenInformation(token, 20, buffer, 4, out length))
                    {
                        return "error:" + Marshal.GetLastWin32Error();
                    }
                    return Marshal.ReadInt32(buffer).ToString();
                }
                finally
                {
                    Marshal.FreeHGlobal(buffer);
                }
            }
            finally
            {
                CloseHandle(token);
            }
        }
        finally
        {
            CloseHandle(handle);
        }
    }
}
'@

if ($Mode -eq 'normal') {
    Add-Type -AssemblyName UIAutomationClient
    Add-Type -AssemblyName UIAutomationTypes
}

function Write-ResultFile {
    param([string]$Name, $Value)
    $path = Join-Path $WorkDirectory $Name
    $json = ConvertTo-Json -InputObject $Value -Depth 12
    [System.IO.File]::WriteAllText($path, $json, $script:Utf8NoBom)
}

function Add-Failure {
    param([System.Collections.Generic.List[string]]$Failures, [bool]$Condition, [string]$Message)
    if (-not $Condition) {
        $Failures.Add($Message)
    }
}

function Get-SystemState {
    $service = Get-CimInstance Win32_Service -Filter "Name='DiagTrack'"
    $delayed = $null
    try {
        $serviceKey = Get-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Services\DiagTrack' -Name DelayedAutostart -ErrorAction Stop
        $delayed = $serviceKey.DelayedAutostart
    } catch {
        $delayed = $null
    }
    $journalPath = Join-Path $env:ProgramData 'Optimi-ez\journal.json'
    $journalExists = Test-Path -LiteralPath $journalPath -PathType Leaf
    $journalSha = $null
    $journalLength = $null
    $journalWrite = $null
    if ($journalExists) {
        $journalSha = (Get-FileHash -Algorithm SHA256 -LiteralPath $journalPath).Hash.ToLowerInvariant()
        $journalItem = Get-Item -LiteralPath $journalPath
        $journalLength = $journalItem.Length
        $journalWrite = $journalItem.LastWriteTimeUtc.ToString('o')
    }
    $dvrValue = $null
    $dvrKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\GameDVR'
    if (Test-Path -LiteralPath $dvrKey) {
        $dvrProperty = Get-ItemProperty -Path $dvrKey -Name HistoricalCaptureEnabled -ErrorAction SilentlyContinue
        if ($null -ne $dvrProperty) {
            $dvrValue = $dvrProperty.HistoricalCaptureEnabled
        }
    }
    $optimi = @(Get-CimInstance Win32_Process | Where-Object { $_.Name -like 'optimi*' } | ForEach-Object {
        [ordered]@{
            name = $_.Name
            process_id = $_.ProcessId
            executable_path = $_.ExecutablePath
            session_id = $_.SessionId
        }
    })
    [ordered]@{
        diagtrack = [ordered]@{
            name = 'DiagTrack'
            state = $service.State
            start_mode = $service.StartMode
            delayed_autostart = $delayed
            process_id = $service.ProcessId
        }
        journal = [ordered]@{
            path = $journalPath
            exists = $journalExists
            sha256 = $journalSha
            length = $journalLength
            last_write_utc = $journalWrite
        }
        game_dvr_historical_capture = $dvrValue
        optimi_processes = $optimi
    }
}

function Test-SystemStateUnchanged {
    param($Before, $After)
    $beforeComparable = [ordered]@{
        diagtrack = $Before.diagtrack
        journal = $Before.journal
        game_dvr_historical_capture = $Before.game_dvr_historical_capture
    }
    $afterComparable = [ordered]@{
        diagtrack = $After.diagtrack
        journal = $After.journal
        game_dvr_historical_capture = $After.game_dvr_historical_capture
    }
    $beforeJson = ConvertTo-Json -InputObject $beforeComparable -Depth 8 -Compress
    $afterJson = ConvertTo-Json -InputObject $afterComparable -Depth 8 -Compress
    return ($beforeJson -ceq $afterJson)
}

function Get-OptimiProcessInfo {
    param([int]$ProcessId)
    $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    $cim = Get-CimInstance Win32_Process -Filter "ProcessId=$ProcessId" -ErrorAction SilentlyContinue
    $sessionId = $null
    if ($null -ne $proc) {
        $sessionId = $proc.SessionId
    } elseif ($null -ne $cim) {
        $sessionId = $cim.SessionId
    }
    $executablePath = $null
    if ($null -ne $cim) {
        $executablePath = $cim.ExecutablePath
    }
    $title = $null
    $handle = 0
    if ($null -ne $proc) {
        $title = $proc.MainWindowTitle
        $handle = $proc.MainWindowHandle.ToInt64()
    }
    $worker = @(Get-Process -Name 'optimi-worker' -ErrorAction SilentlyContinue)
    $consent = @(Get-Process -Name 'consent' -ErrorAction SilentlyContinue)
    $webview = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue)
    [ordered]@{
        pid = $ProcessId
        running = ($null -ne $proc -or $null -ne $cim)
        executable_path = $executablePath
        session_id = $sessionId
        integrity_sid = [UiPrivilegeProbe]::IntegritySid($ProcessId)
        token_is_elevated = [UiPrivilegeProbe]::Elevation($ProcessId)
        main_window_title = $title
        main_window_handle = $handle
        worker_process_count = $worker.Count
        consent_process_count = $consent.Count
        webview2_process_count = $webview.Count
    }
}

function Get-UiSnapshot {
    param([long]$WindowHandle)
    $result = [ordered]@{ available = $false; buttons = @(); texts = @() }
    if ($WindowHandle -eq 0) {
        return $result
    }
    try {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$WindowHandle)
    } catch {
        return $result
    }
    if ($null -eq $root) {
        return $result
    }
    $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    $buttons = New-Object System.Collections.Generic.List[string]
    $texts = New-Object System.Collections.Generic.List[string]
    foreach ($item in $all) {
        try {
            $current = $item.Current
            $type = $current.ControlType.ProgrammaticName
            $name = [string]$current.Name
            if ($type -eq 'ControlType.Button') {
                $buttons.Add("$name|enabled=$($current.IsEnabled)|auto=$($current.AutomationId)")
            } elseif ($name.Trim().Length -gt 0 -and $name.Length -le 240) {
                $texts.Add($name.Trim())
            }
        } catch {
        }
    }
    $result.available = $true
    $result.buttons = @($buttons | Select-Object -Unique)
    $result.texts = @($texts | Select-Object -Unique)
    return $result
}

function Get-ApplyButtonCandidates {
    param([long]$WindowHandle)
    $candidates = New-Object System.Collections.Generic.List[object]
    if ($WindowHandle -eq 0) {
        return $candidates
    }
    $root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$WindowHandle)
    if ($null -eq $root) {
        return $candidates
    }
    $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($item in $all) {
        try {
            $current = $item.Current
            if ($current.ControlType.ProgrammaticName -eq 'ControlType.Button' -and $current.Name -eq 'Apply and verify' -and $current.IsEnabled) {
                $candidates.Add($item)
            }
        } catch {
        }
    }
    return $candidates
}

function Invoke-ApplyButton {
    param([long]$WindowHandle)
    $candidates = Get-ApplyButtonCandidates -WindowHandle $WindowHandle
    if ($candidates.Count -eq 0) {
        return 0
    }
    $pattern = $candidates[0].GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
    $pattern.Invoke()
    return $candidates.Count
}

function Get-VisibleProcessWindows {
    param([int]$ProcessId)
    $windows = @([UiPrivilegeProbe]::Windows($ProcessId) | Where-Object { $_.Visible } | ForEach-Object {
        [ordered]@{
            hwnd = $_.Hwnd
            class_name = $_.ClassName
            title = $_.Title
            children = @($_.Children)
        }
    })
    return $windows
}

function Get-AppWindowInfo {
    param([int]$ProcessId)
    $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if ($null -eq $proc) {
        return $null
    }
    $proc.Refresh()
    $handle = $proc.MainWindowHandle.ToInt64()
    $title = [string]$proc.MainWindowTitle
    if ($handle -ne 0 -and -not [string]::IsNullOrWhiteSpace($title)) {
        return [pscustomobject]@{ Handle = $handle; Title = $title }
    }
    $windows = @([UiPrivilegeProbe]::Windows($ProcessId) | Where-Object { $_.Visible -and -not [string]::IsNullOrWhiteSpace($_.Title) })
    if ($windows.Count -gt 0) {
        return [pscustomobject]@{ Handle = [long]$windows[0].Hwnd; Title = [string]$windows[0].Title }
    }
    if ($handle -ne 0) {
        return [pscustomobject]@{ Handle = $handle; Title = $title }
    }
    return $null
}

function Test-AnyTextMatches {
    param([string[]]$Texts, [string]$Pattern)
    foreach ($text in @($Texts)) {
        if ($text -like $Pattern) {
            return $true
        }
    }
    return $false
}

if ($Mode -eq 'normal') {
    $failures = New-Object System.Collections.Generic.List[string]
    Write-Output 'normal: capturing baseline state'
    $before = Get-SystemState
    $preExisting = @($before.optimi_processes)
    $webviewPidsBefore = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id } | Sort-Object)
    Add-Failure $failures ($preExisting.Count -eq 0) 'pre-existing optimi process present before normal launch'

    $launchStart = Get-Date
    $app = Start-Process -FilePath $Executable -PassThru
    $windowHandle = 0L
    $windowTitle = ''
    $windowOpenSeconds = $null
    $uacDuringStartup = $false
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline) {
        if (@(Get-Process -Name 'consent' -ErrorAction SilentlyContinue).Count -gt 0) {
            $uacDuringStartup = $true
        }
        if ($app.HasExited) {
            break
        }
        $windowInfo = Get-AppWindowInfo -ProcessId $app.Id
        if ($null -ne $windowInfo -and -not [string]::IsNullOrWhiteSpace($windowInfo.Title)) {
            $windowHandle = $windowInfo.Handle
            $windowTitle = $windowInfo.Title
            $windowOpenSeconds = ((Get-Date) - $launchStart).TotalSeconds
            break
        }
        Start-Sleep -Milliseconds 300
    }
    Write-Output "normal: window handle=$windowHandle title=$windowTitle exited=$($app.HasExited)"
    Add-Failure $failures (-not $app.HasExited) 'normal launch exited before opening the main window'
    Add-Failure $failures ($windowHandle -ne 0) 'normal launch did not open a main window'
    Add-Failure $failures (-not $uacDuringStartup) 'UAC consent process observed during normal launch'

    $previewLoaded = $false
    $previewStatus = ''
    $previewSnapshot = [ordered]@{ available = $false; buttons = @(); texts = @() }
    $applyCandidateCount = 0
    if ($windowHandle -ne 0 -and -not $app.HasExited) {
        $deadline = (Get-Date).AddSeconds(45)
        while ((Get-Date) -lt $deadline) {
            if (@(Get-Process -Name 'consent' -ErrorAction SilentlyContinue).Count -gt 0) {
                $uacDuringStartup = $true
            }
            $windowInfo = Get-AppWindowInfo -ProcessId $app.Id
            if ($null -eq $windowInfo) {
                if ($app.HasExited) {
                    break
                }
                Start-Sleep -Milliseconds 300
                continue
            }
            $windowHandle = $windowInfo.Handle
            $windowTitle = $windowInfo.Title
            $previewSnapshot = Get-UiSnapshot -WindowHandle $windowHandle
            $previewStatusText = @($previewSnapshot.texts | Where-Object { $_ -eq 'Preview generated from the live system.' })
            if ($previewStatusText.Count -gt 0) {
                $previewStatus = $previewStatusText[0]
            }
            $applyCandidateCount = (Get-ApplyButtonCandidates -WindowHandle $windowHandle).Count
            if ($previewStatus -eq 'Preview generated from the live system.' -and $applyCandidateCount -gt 0) {
                $previewLoaded = $true
                break
            }
            Start-Sleep -Milliseconds 500
        }
    }
    if (-not $previewLoaded) {
        if ($windowHandle -ne 0) {
            $previewSnapshot = Get-UiSnapshot -WindowHandle $windowHandle
        }
        $previewStatusText = @($previewSnapshot.texts | Where-Object { $_ -eq 'Preview generated from the live system.' })
        if ($previewStatusText.Count -gt 0) {
            $previewStatus = $previewStatusText[0]
        }
        if ($windowHandle -ne 0) {
            $applyCandidateCount = (Get-ApplyButtonCandidates -WindowHandle $windowHandle).Count
        }
        $previewLoaded = ($previewStatus -eq 'Preview generated from the live system.' -and $applyCandidateCount -gt 0)
    }
    Write-Output "normal: previewLoaded=$previewLoaded status='$previewStatus' applyButtons=$applyCandidateCount buttons=$(@($previewSnapshot.buttons).Count) texts=$(@($previewSnapshot.texts).Count)"
    Add-Failure $failures $previewLoaded 'read-only preview did not reach the ready state with an enabled Apply and verify button'
    Add-Failure $failures (-not $uacDuringStartup) 'UAC consent process observed while reading the preview'

    $appInfo = Get-OptimiProcessInfo -ProcessId $app.Id
    $webviewPidsDuringLaunch = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id } | Sort-Object)
    $newWebviewPidsDuringLaunch = @($webviewPidsDuringLaunch | Where-Object { $webviewPidsBefore -notcontains $_ })
    Add-Failure $failures ($appInfo.session_id -eq 1) "normal UI process session was $($appInfo.session_id), expected 1"
    Add-Failure $failures ($appInfo.integrity_sid -eq 'S-1-16-8192') "normal UI process integrity was $($appInfo.integrity_sid), expected S-1-16-8192"
    Add-Failure $failures ($appInfo.token_is_elevated -eq '0') "normal UI process TokenElevation was $($appInfo.token_is_elevated), expected 0"
    Add-Failure $failures ($appInfo.worker_process_count -eq 0) "normal launch started $($appInfo.worker_process_count) optimi-worker process(es)"
    Add-Failure $failures ($appInfo.consent_process_count -eq 0) "normal launch observed $($appInfo.consent_process_count) consent process(es)"
    Add-Failure $failures ($newWebviewPidsDuringLaunch.Count -gt 0) 'normal launch did not start new WebView2 processes for the main UI'

    $afterPreview = Get-SystemState
    $previewStateUnchanged = Test-SystemStateUnchanged -Before $before -After $afterPreview
    Add-Failure $failures $previewStateUnchanged 'system or journal state changed while reading the preview'

    $applyInvoked = $false
    $applyCandidateCountBefore = 0
    $consentObserved = $false
    $consentSeenSeconds = $null
    $consentExited = $false
    $workerWhilePrompt = $null
    $uiStatusAfterCancel = ''
    $uiStatusMatched = $false
    $afterCancel = $afterPreview
    $appInfoAfterCancel = $null
    if ($previewLoaded -and -not $app.HasExited) {
        $applyCandidateCountBefore = $applyCandidateCount
        $invokeStart = Get-Date
        Write-Output 'normal: invoking enabled Apply and verify button'
        try {
            $invokeCount = Invoke-ApplyButton -WindowHandle $windowHandle
            $applyInvoked = ($invokeCount -gt 0)
        } catch {
            $failures.Add("invoking Apply and verify failed: $($_.Exception.Message)")
        }
        Write-Output "normal: applyInvoked=$applyInvoked"
        if ($applyInvoked) {
            $deadline = (Get-Date).AddSeconds(30)
            while ((Get-Date) -lt $deadline) {
                if (@(Get-Process -Name 'consent' -ErrorAction SilentlyContinue).Count -gt 0) {
                    $consentObserved = $true
                    $consentSeenSeconds = ((Get-Date) - $invokeStart).TotalSeconds
                    [System.IO.File]::WriteAllText((Join-Path $WorkDirectory 'uac-pending.marker'), (Get-Date).ToUniversalTime().ToString('o'), $script:Utf8NoBom)
                    break
                }
                if ($app.HasExited) {
                    break
                }
                Start-Sleep -Milliseconds 200
            }
            if ($consentObserved) {
                $workerWhilePrompt = @(Get-Process -Name 'optimi-worker' -ErrorAction SilentlyContinue).Count
                Write-Output "normal: consent observed after $consentSeenSeconds s; workerCount=$workerWhilePrompt; waiting for cancel"
                $deadline = (Get-Date).AddSeconds(120)
                while ((Get-Date) -lt $deadline) {
                    if (@(Get-Process -Name 'consent' -ErrorAction SilentlyContinue).Count -eq 0) {
                        $consentExited = $true
                        break
                    }
                    Start-Sleep -Milliseconds 250
                }
                Write-Output "normal: consentExited=$consentExited"
                if ($consentExited -and -not $app.HasExited) {
                    $deadline = (Get-Date).AddSeconds(30)
                    while ((Get-Date) -lt $deadline) {
                        $statusSnapshot = Get-UiSnapshot -WindowHandle $windowHandle
                        $statusMatches = @($statusSnapshot.texts | Where-Object { $_ -like '*Windows approval was cancelled*' })
                        if ($statusMatches.Count -gt 0) {
                            $uiStatusAfterCancel = $statusMatches[0]
                            $uiStatusMatched = $true
                            break
                        }
                        Start-Sleep -Milliseconds 400
                    }
                }
            }
            $appInfoAfterCancel = Get-OptimiProcessInfo -ProcessId $app.Id
            $afterCancel = Get-SystemState
        }
    }

    Add-Failure $failures $applyInvoked 'no enabled Apply and verify button could be invoked'
    Add-Failure $failures $consentObserved 'UAC consent process was not observed after explicit Apply'
    Add-Failure $failures ($workerWhilePrompt -eq 0) "worker process started before UAC approval (count $workerWhilePrompt)"
    Add-Failure $failures $consentExited 'UAC consent process did not exit after cancellation'
    Add-Failure $failures $uiStatusMatched 'UI did not report the cancelled elevation after UAC cancellation'
    if ($null -ne $appInfoAfterCancel) {
        Add-Failure $failures ($appInfoAfterCancel.running) 'UI process exited after UAC cancellation'
        Add-Failure $failures ($appInfoAfterCancel.integrity_sid -eq 'S-1-16-8192') "UI integrity after cancellation was $($appInfoAfterCancel.integrity_sid), expected S-1-16-8192"
        Add-Failure $failures ($appInfoAfterCancel.token_is_elevated -eq '0') "UI TokenElevation after cancellation was $($appInfoAfterCancel.token_is_elevated), expected 0"
        Add-Failure $failures ($appInfoAfterCancel.worker_process_count -eq 0) "worker process remained after UAC cancellation (count $($appInfoAfterCancel.worker_process_count))"
        Add-Failure $failures ($appInfoAfterCancel.consent_process_count -eq 0) "consent process remained after UAC cancellation (count $($appInfoAfterCancel.consent_process_count))"
    }
    $cancelStateUnchanged = Test-SystemStateUnchanged -Before $afterPreview -After $afterCancel
    Add-Failure $failures $cancelStateUnchanged 'system or journal state changed during the cancelled Apply'

    $appClosed = $false
    $appExitCode = $null
    if (-not $app.HasExited) {
        $null = $app.CloseMainWindow()
        if ($app.WaitForExit(10000)) {
            $appClosed = $true
        } else {
            Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
            if ($app.WaitForExit(5000)) {
                $appClosed = $true
            }
        }
    } else {
        $appClosed = $true
    }
    if ($app.HasExited) {
        $appExitCode = $app.ExitCode
    }
    $closeDeadline = (Get-Date).AddSeconds(15)
    while ((Get-Date) -lt $closeDeadline) {
        $remainingNewWebview = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | Where-Object { $webviewPidsBefore -notcontains $_.Id })
        if ($remainingNewWebview.Count -eq 0) {
            break
        }
        Start-Sleep -Milliseconds 500
    }
    $webviewPidsAfterClose = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id } | Sort-Object)
    $remainingNewWebviewPids = @($webviewPidsAfterClose | Where-Object { $webviewPidsBefore -notcontains $_ })

    $result = [ordered]@{
        mode = 'normal'
        passed = ($failures.Count -eq 0)
        failures = @($failures)
        system_state_before = $before
        normal_launch = [ordered]@{
            executable = $Executable
            pid = $app.Id
            window_handle = $windowHandle
            window_title = $windowTitle
            window_open_seconds = $windowOpenSeconds
            uac_prompt_observed = $uacDuringStartup
            webview2_processes_before = $webviewPidsBefore
            webview2_processes_during = $webviewPidsDuringLaunch
            webview2_processes_started = $newWebviewPidsDuringLaunch
            process = $appInfo
        }
        preview = [ordered]@{
            loaded = $previewLoaded
            status_text = $previewStatus
            apply_button_candidates = $applyCandidateCount
            uac_prompt_observed = $uacDuringStartup
            worker_process_count = $appInfo.worker_process_count
            system_state_after = $afterPreview
            system_state_unchanged = $previewStateUnchanged
            system_state_compared_fields = @('diagtrack', 'journal', 'game_dvr_historical_capture')
            snapshot = $previewSnapshot
        }
        apply_cancel = [ordered]@{
            apply_invoked = $applyInvoked
            apply_button_candidates = $applyCandidateCountBefore
            consent_process_observed = $consentObserved
            consent_seen_seconds_after_click = $consentSeenSeconds
            worker_process_count_while_prompt = $workerWhilePrompt
            consent_process_exited = $consentExited
            ui_status_after_cancel = $uiStatusAfterCancel
            ui_status_matched = $uiStatusMatched
            process_after = $appInfoAfterCancel
            system_state_after = $afterCancel
            system_state_unchanged = $cancelStateUnchanged
            system_state_compared_fields = @('diagtrack', 'journal', 'game_dvr_historical_capture')
        }
        cleanup = [ordered]@{
            app_closed = $appClosed
            app_exit_code = $appExitCode
            webview2_processes_after_close = $webviewPidsAfterClose
            webview2_processes_still_running_from_launch = $remainingNewWebviewPids
        }
    }
    Write-ResultFile -Name 'normal-result.json' -Value $result
    Write-Output "normal: passed=$($result.passed) failures=$($failures.Count)"
    if ($result.passed) {
        exit 0
    }
    exit 2
}

if ($Mode -eq 'elevate-request') {
    $marker = Join-Path $WorkDirectory 'elev-request.marker'
    [System.IO.File]::WriteAllText($marker, (Get-Date).ToUniversalTime().ToString('o'), $script:Utf8NoBom)
    $powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    Write-Output 'elevate-request: requesting UAC approval for elevated child'
    $process = Start-Process -FilePath $powershell -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, '-Mode', 'elevated-child', '-WorkDirectory', $WorkDirectory, '-Executable', $Executable) -Verb RunAs -PassThru -Wait
    if ($null -eq $process) {
        Write-Output 'elevate-request: elevated process handle was null'
        exit 3
    }
    Write-Output "elevate-request: elevated exit=$($process.ExitCode)"
    exit $process.ExitCode
}

if ($Mode -eq 'elevated-child') {
    $failures = New-Object System.Collections.Generic.List[string]
    $self = Get-Process -Id $PID
    $selfInfo = [ordered]@{
        pid = $PID
        session_id = $self.SessionId
        integrity_sid = [UiPrivilegeProbe]::IntegritySid($PID)
        token_is_elevated = [UiPrivilegeProbe]::Elevation($PID)
    }
    Write-Output "elevated-child: self session=$($selfInfo.session_id) integrity=$($selfInfo.integrity_sid) elevated=$($selfInfo.token_is_elevated)"
    Add-Failure $failures ($selfInfo.integrity_sid -eq 'S-1-16-12288') "elevated parent integrity was $($selfInfo.integrity_sid), expected S-1-16-12288"
    Add-Failure $failures ($selfInfo.token_is_elevated -eq '1') "elevated parent TokenElevation was $($selfInfo.token_is_elevated), expected 1"

    $before = Get-SystemState
    $webviewPidsBefore = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id } | Sort-Object)
    $webviewBefore = $webviewPidsBefore.Count
    $app = Start-Process -FilePath $Executable -PassThru
    $dialog = $null
    $visibleWindows = @()
    $deadline = (Get-Date).AddSeconds(20)
    while ((Get-Date) -lt $deadline) {
        $visibleWindows = Get-VisibleProcessWindows -ProcessId $app.Id
        $dialog = $visibleWindows | Where-Object { $_.class_name -eq '#32770' } | Select-Object -First 1
        if ($null -ne $dialog) {
            break
        }
        if ($app.HasExited) {
            break
        }
        Start-Sleep -Milliseconds 300
    }
    Write-Output "elevated-child: app pid=$($app.Id) dialog=$($null -ne $dialog) visibleWindows=$($visibleWindows.Count)"
    Add-Failure $failures ($null -ne $dialog) 'launching the UI from an elevated parent did not display a native diagnostic dialog'
    $dialogText = ''
    if ($null -ne $dialog) {
        $dialogText = [string]::Join(' | ', @($dialog.children))
    }
    Add-Failure $failures ($dialogText -like '*started with administrator privileges*') "startup diagnostic did not explain the elevated token: $dialogText"
    Add-Failure $failures ($dialogText -like '*start Optimi-ez normally*') "startup diagnostic did not instruct relaunching normally: $dialogText"
    $nonDialogWindows = @($visibleWindows | Where-Object { $_.class_name -ne '#32770' })
    Add-Failure $failures ($nonDialogWindows.Count -eq 0) "elevated launch created $(($nonDialogWindows.Count)) non-dialog window(s) before exit"

    $appInfo = $null
    $webviewPidsDuring = @()
    $newWebviewPidsDuring = @()
    if (-not $app.HasExited) {
        $appInfo = Get-OptimiProcessInfo -ProcessId $app.Id
        $webviewPidsDuring = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id } | Sort-Object)
        $newWebviewPidsDuring = @($webviewPidsDuring | Where-Object { $webviewPidsBefore -notcontains $_ })
        Add-Failure $failures ($appInfo.integrity_sid -eq 'S-1-16-12288') "elevated-parent UI integrity was $($appInfo.integrity_sid), expected S-1-16-12288"
        Add-Failure $failures ($appInfo.token_is_elevated -eq '1') "elevated-parent UI TokenElevation was $($appInfo.token_is_elevated), expected 1"
        Add-Failure $failures ($appInfo.worker_process_count -eq 0) "elevated launch started $($appInfo.worker_process_count) optimi-worker process(es)"
        Add-Failure $failures ($newWebviewPidsDuring.Count -eq 0) "elevated launch started $($newWebviewPidsDuring.Count) new WebView2 process(es)"
    }

    $exitCode = $null
    if ($null -ne $dialog) {
        $closed = [UiPrivilegeProbe]::Post([long]$dialog.hwnd, 0x0111, 1, 0)
        Write-Output "elevated-child: dismissed dialog posted=$closed"
        if (-not $app.WaitForExit(10000)) {
            $closedClose = [UiPrivilegeProbe]::Post([long]$dialog.hwnd, 0x0010, 0, 0)
            Write-Output "elevated-child: posted WM_CLOSE=$closedClose"
            if (-not $app.WaitForExit(5000)) {
                Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
                $null = $app.WaitForExit(5000)
            }
        }
    } elseif (-not $app.HasExited) {
        Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
        $null = $app.WaitForExit(5000)
    }
    if ($app.HasExited) {
        $exitCode = $app.ExitCode
    }
    Write-Output "elevated-child: app exited=$($app.HasExited) exitCode=$exitCode"
    Add-Failure $failures ($app.HasExited) 'elevated-parent UI process did not exit after dismissing the diagnostic'
    Add-Failure $failures ($null -ne $exitCode -and $exitCode -ne 0) "elevated-parent UI exit code was $exitCode, expected non-zero"

    Start-Sleep -Seconds 2
    $after = Get-SystemState
    $windowsAfter = @(Get-VisibleProcessWindows -ProcessId $app.Id)
    $remainingApp = @(Get-Process -Id $app.Id -ErrorAction SilentlyContinue)
    $workerAfter = @(Get-Process -Name 'optimi-worker' -ErrorAction SilentlyContinue)
    $webviewPidsAfter = @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id } | Sort-Object)
    $webviewAfter = $webviewPidsAfter.Count
    $newWebviewPidsAfter = @($webviewPidsAfter | Where-Object { $webviewPidsBefore -notcontains $_ })
    $stateUnchanged = Test-SystemStateUnchanged -Before $before -After $after
    Add-Failure $failures $stateUnchanged 'system or journal state changed during elevated-parent launch'
    Add-Failure $failures ($remainingApp.Count -eq 0) 'elevated-parent UI process remained after refusal'
    Add-Failure $failures ($workerAfter.Count -eq 0) "elevated-parent launch left $($workerAfter.Count) optimi-worker process(es)"
    Add-Failure $failures ($newWebviewPidsAfter.Count -eq 0) "elevated-parent launch left $($newWebviewPidsAfter.Count) new WebView2 process(es)"
    Add-Failure $failures ($windowsAfter.Count -eq 0) "elevated-parent UI left $($windowsAfter.Count) visible window(s)"

    $dialogClass = $null
    $dialogChildren = @()
    if ($null -ne $dialog) {
        $dialogClass = $dialog.class_name
        $dialogChildren = @($dialog.children)
    }
    $result = [ordered]@{
        mode = 'elevated-child'
        passed = ($failures.Count -eq 0)
        failures = @($failures)
        parent = $selfInfo
        before_state = $before
        launch = [ordered]@{
            executable = $Executable
            pid = $app.Id
            visible_windows = $visibleWindows
            dialog_class = $dialogClass
            dialog_children = $dialogChildren
            dialog_text = $dialogText
            process = $appInfo
            webview2_processes_before = $webviewPidsBefore
            webview2_processes_during = $webviewPidsDuring
            webview2_processes_started = $newWebviewPidsDuring
            exit_code = $exitCode
        }
        after_state = $after
        system_state_unchanged = $stateUnchanged
        system_state_compared_fields = @('diagtrack', 'journal', 'game_dvr_historical_capture')
        remaining_app_processes = @($remainingApp).Count
        remaining_worker_processes = @($workerAfter).Count
        webview2_processes_after = $webviewAfter
        webview2_processes_still_running_from_launch = $newWebviewPidsAfter
        windows_after = $windowsAfter
    }
    Write-ResultFile -Name 'elevated-result.json' -Value $result
    Write-Output "elevated-child: passed=$($result.passed) failures=$($failures.Count)"
    if ($result.passed) {
        exit 0
    }
    exit 2
}
