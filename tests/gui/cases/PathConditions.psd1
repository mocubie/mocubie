@{
    Fixture = 'conditions'
    App = 'inspect'
    SampleInputs = $true
    # Switch IDs follow declaration order: file, text, recursive, preserve.
    Steps = @(
        'wait 350'
        'find id:flag-1'
        'find id:flag-2'
        @{ Find = 'id:flag-3'; Count = 0 }
        @{ Find = 'id:flag-4'; Count = 0 }
        'screenshot file.png'
        'click role:textinput'
        'key ctrl-a'
        'type home/photos'
        'wait 350'
        @{ Find = 'id:flag-1'; Count = 0 }
        @{ Find = 'id:flag-2'; Count = 0 }
        'find id:flag-3'
        'find id:flag-4'
        'screenshot folder.png'
        'click id:flag-3'
        'frame 3'
        @{ Find = 'id:flag-4'; Count = 0 }
        'click role:textinput'
        'key ctrl-a'
        'type home/absent.txt'
        'wait 350'
        @{ Find = 'id:flag-1'; Count = 0 }
        @{ Find = 'id:flag-2'; Count = 0 }
        @{ Find = 'id:flag-3'; Count = 0 }
        'click id:run'
        'wait 500'
        @{ Find = 'id:field-issue-0'; Count = 1; LabelPattern = 'path is missing or has the wrong type' }
        'screenshot missing.png'
        'click role:textinput'
        'key ctrl-a'
        'type home/photos'
        'key ctrl-a'
        'type home/sample.txt'
        'wait 350'
        @{ Find = 'id:field-issue-0'; Count = 0 }
        'find id:flag-1'
        'find id:flag-2'
        @{ Find = 'id:flag-3'; Count = 0 }
        'screenshot restored.png'
    )
}
