@{
    Fixture = 'results'
    App = 'recognize'
    Steps = @(
        @{ Find = 'id:progress-value'; Count = 1; LabelPattern = '^42%$' }
        @{ Find = 'id:stage-message'; Count = 0 }
        'screenshot recognize.png'
    )
}
