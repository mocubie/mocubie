@{
    Fixture = 'batch'
    App = 'folder'
    SampleInputs = $true
    Steps = @(
        'wait 350'
        @{ Find = 'id:paths-0'; Count = 1; LabelPattern = '^(?:[A-Za-z]:)?[\\/].+[\\/]home[\\/]sample\.txt$' }
        @{ Find = 'id:file-name-0-0'; Count = 0 }
        'find id:flag-2'
        @{ Find = 'id:flag-4'; Count = 0 }
        @{ Find = 'id:form-status'; Count = 1; LabelPattern = '^skipped\s+·\s+141 ms$' }
        'find label:"The report already exists."'
        @{ Find = 'id:error-details'; Count = 0 }
        'find role:button label:"Run again"'
        'screenshot skipped.png'
    )
}
