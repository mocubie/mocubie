@{
    Fixture = 'batch'
    App = 'inspect'
    Steps = @(
        'find label:"Selected 2 items"'
        @{ Find = 'id:flag-2'; Count = 0 }
        @{ Find = 'id:flag-3'; Count = 0 }
        'click label:"Selected 2 items"'
        'find role:menuitem label:"Choose files"'
        'find role:menuitem label:"Choose folder"'
        'key escape'
        'find id:retry-failed'
        'screenshot items.png'
        'click role:button label:"View item results"'
        'find id:open-0'
        'find id:export-csv'
        'screenshot item.png'
        'click id:back-to-items'
        'click id:outputs-tab'
        @{ Find = 'id:open-0'; Count = 0 }
        'screenshot summary.png'
        'click id:items-tab'
        'click id:retry-failed'
        @{ TargetWindow = 2 }
        'wait 300'
        'find label:"Selected 2 items"'
        'find role:textinput'
        'screenshot retry.png'
        'click id:file-0-0-0'
        'wait 350'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]two\.txt$' }
        @{ Find = 'id:file-name-0-0'; Count = 0 }
        @{ Find = 'id:file-0-0-0'; Count = 0 }
        @{ Find = 'role:textinput'; Count = 0 }
        'screenshot changed.png'
        'move id:paths-0'
        'wait 1000'
        'screenshot file-path.png'
        'click id:paths-0'
        'find role:menuitem label:"Choose files"'
        'find role:menuitem label:"Choose folder"'
        'key escape'
        'wait 250'
        'click id:clear-paths-0'
        'wait 250'
        @{ Find = 'role:menuitem'; Count = 0 }
        @{ Find = 'id:clear-paths-0'; Count = 0 }
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^Choose files or a folder$' }
        'click id:paths-0'
        'find role:menuitem label:"Choose folder"'
    )
}
