@{
    Fixture = 'results'
    App = 'download'
    Steps = @(
        @{ Find = 'id:stage-message'; Count = 1; LabelPattern = '36\.5 / 73\.1 MiB' }
        @{ Find = 'id:progress-value'; Count = 0 }
        'screenshot download.png'
    )
}
