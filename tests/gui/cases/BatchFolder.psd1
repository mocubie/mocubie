@{
    Fixture = 'batch'
    App = 'folder'
    Steps = @(
        'wait 350'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]documents$' }
        @{ Find = 'id:file-name-0-0'; Count = 0 }
        'find id:flag-2'
        'find id:flag-4'
        @{ Find = 'id:flag-5'; Count = 0 }
        'click id:flag-2'
        'click id:flag-4'
        'wait 250'
        'screenshot folder.png'
        'move id:paths-0'
        'wait 1000'
        'screenshot folder-path.png'
        'click id:clear-paths-0'
        'wait 200'
        @{ Find = 'role:menuitem'; Count = 0 }
        @{ Find = 'id:clear-paths-0'; Count = 0 }
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^Choose files or a folder$' }
        'find id:flag-2'
        @{ Find = 'id:flag-4'; Count = 0 }
        'screenshot empty.png'
    )
}
