@{
    Steps = @(
        'click id:host-guide'
        @{ TargetWindow = 2 }
        'wait 350'
        'key ctrl-f'
        'type app'
        'wait 250'
        'click id:next'
        'screenshot guide-search.png'
        'click id:prev'
    )
}
