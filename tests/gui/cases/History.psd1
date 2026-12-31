@{
    SamplePackage = $true
    SampleHistory = $true
    Steps = @(
        'click id:history'
        @{ TargetWindow = 2 }
        'wait 300'
        @{ Find = 'role:button label:"View run log"'; Count = 4 }
        @{ Find = 'role:image label:"Development folder"'; Count = 3 }
        'wait 300'
        'find label:"Sample app"'
        'find role:label label:"skipped"'
        'find label:"Dev sample"'
        'find label:"Other copy"'
        'find label:"org.example.gui-installed/sample"'
        @{ Find = 'role:button label:"Outputs (0)"'; Count = 0 }
        'find role:button label:"Outputs (1)"'
        'find role:button label:"Outputs (3)"'
        @{ Find = 'role:button label:"Preview"'; Count = 0 }
        @{ Find = 'role:button label:"Open"'; Count = 0 }
        @{ Find = 'role:button label:"Show in folder"'; Count = 0 }
        @{ Find = 'role:button label:"View all outputs"'; Count = 0 }
        'screenshot durations.png'
        'move label:"Sample app"'
        'wait 1000'
        'screenshot installed-id.png'
        'move label:"Dev sample"'
        'wait 1000'
        'screenshot development-id.png'
        'move label:"org.example.gui-installed/sample"'
        'wait 1000'
        'screenshot fallback-id.png'
        'click role:button label:"Outputs (1)"'
        'wait 250'
        @{ Find = 'role:button label:"Preview"'; Count = 0 }
        'find role:button label:"Open"'
        'find role:button label:"Show in folder"'
        'screenshot single-output.png'
        'click id:dismiss'
        'wait 250'
        'click role:button label:"Outputs (3)"'
        'wait 250'
        @{ Find = 'role:button label:"Preview"'; Count = 0 }
        @{ Find = 'role:button label:"Open"'; Count = 3 }
        @{ Find = 'role:button label:"Show in folder"'; Count = 3 }
        'screenshot multiple-outputs.png'
        'click id:dismiss'
        'wait 250'
        @{ Find = 'role:button label:"Open"'; Count = 0 }
        @{ Find = 'role:button label:"Show in folder"'; Count = 0 }
    )
}
