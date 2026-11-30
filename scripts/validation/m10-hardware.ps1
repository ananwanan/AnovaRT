# SPDX-License-Identifier: Apache-2.0
[CmdletBinding(DefaultParameterSetName = 'Program')]
param(
    [ValidateSet('hsi-no-heap', 'hsi-tlsf', 'hse-no-heap', 'hse-tlsf')]
    [string] $Profile = 'hsi-no-heap',
    [string] $Port,
    [ValidateRange(1, 3600)]
    [int] $TimeoutSeconds,
    [string] $OutputDirectory = 'target/m10/evidence',
    [Parameter(ParameterSetName = 'Build')]
    [switch] $BuildOnly,
    [Parameter(ParameterSetName = 'Preview')]
    [switch] $DryRun,
    [Parameter(ParameterSetName = 'Program')]
    [switch] $AuthorizeFlash
)

if (!$PSBoundParameters.ContainsKey("OutputDirectory")) {
    $PSBoundParameters["OutputDirectory"] = $OutputDirectory
}
& "$PSScriptRoot/m9-hardware.ps1" -Workload m10 @PSBoundParameters
