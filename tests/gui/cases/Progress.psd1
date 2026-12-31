@{
    Fixture = 'results'
    App = 'progress'
    Steps = @(
        @{ Find = 'id:progress-value'; Count = 1; LabelPattern = '^3 / 12\s+25%$' }
        @{ Find = 'id:form-status'; Count = 1; LabelPattern = '^Running\s+\d+:\d\d:\d\d\s+·\s+Est\. remaining \d+:\d\d:\d\d$' }
        'screenshot remaining.png'
        'click id:run'
        'frame 2'
        @{ Find = 'id:form-status'; Count = 1; LabelPattern = '^Cancelling…\s+\d+:\d\d:\d\d$' }
        'screenshot cancelling.png'
    )
}
