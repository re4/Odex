# Windows PowerShell 5.1, local System.Speech dictation. No microphone access.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$audio = [IO.MemoryStream]::new()
try {
    [Console]::OpenStandardInput().CopyTo($audio)
    $audio.Position = 0
    Add-Type -AssemblyName System.Speech
    $installed = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers()
    if ($installed.Count -eq 0) { exit 2 }
    $info = $installed | Where-Object { $_.Culture.Name -eq [Globalization.CultureInfo]::CurrentUICulture.Name } | Select-Object -First 1
    if (!$info) { $info = $installed[0] }
    $engine = [System.Speech.Recognition.SpeechRecognitionEngine]::new($info)
    $engine.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
    $format = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(16000,
        [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
        [System.Speech.AudioFormat.AudioChannel]::Mono)
    $engine.SetInputToAudioStream($audio, $format)
    $engine.InitialSilenceTimeout = [TimeSpan]::FromSeconds(60)
    while ($audio.Position -lt $audio.Length) {
        $result = $engine.Recognize()
        if (!$result) { break }
        if ($result.Text) { [Console]::Write($result.Text + ' ') }
    }
} catch {
    exit 1
} finally {
    if ($engine) { $engine.Dispose() }
    $audio.Dispose()
}
