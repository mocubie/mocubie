@{
    Fixture = 'picker'
    App = 'inspect'
    SampleInputs = $true
    Steps = @(
        'find label:"Selected 2 items"'
        'click role:textinput'
        'type SavedOutput'
        @{ Find = 'role:textinput'; Count = 1; Value = 'SavedOutput' }
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Add preset"'
        'wait 250'
        'find label:"Save input and output paths"'
        'click label:"Preset name"'
        'type Only options'
        'screenshot unchecked.png'
        'click id:save-preset'
        'wait 250'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Add preset"'
        'wait 250'
        'click label:"Preset name"'
        'type With paths'
        'click label:"Save input and output paths"'
        'wait 250'
        'screenshot checked.png'
        'click id:save-preset'
        'wait 250'
        'click id:file-0-0-0'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]photos$' }
        @{ Find = 'id:file-name-0-0'; Count = 0 }
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Reset parameters"'
        'click role:textinput'
        'type CurrentOutput'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Only options"'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]photos$' }
        @{ Find = 'role:textinput'; Count = 1; Value = 'CurrentOutput' }
        'screenshot unchanged.png'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"With paths"'
        'find label:"Selected 2 items"'
        @{ Find = 'id:file-name-0-0'; Count = 1; LabelPattern = '^sample\.txt$' }
        @{ Find = 'id:file-name-0-1'; Count = 1; LabelPattern = '^photos$' }
        @{ Find = 'role:textinput'; Count = 1; Value = 'SavedOutput' }
        'screenshot restored.png'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Add preset"'
        'wait 250'
        'screenshot reopened.png'
        'click label:"Preset name"'
        'type With paths'
        'click id:save-preset'
        'wait 250'
        'click role:button label:"Replace"'
        'wait 250'
        'click id:file-0-0-0'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Reset parameters"'
        'click role:textinput'
        'type AnotherOutput'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"With paths"'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]photos$' }
        @{ Find = 'role:textinput'; Count = 1; Value = 'AnotherOutput' }
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Reset parameters"'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]photos$' }
    )
}
