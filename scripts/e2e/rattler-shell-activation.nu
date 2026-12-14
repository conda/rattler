#!/usr/bin/env nu

# E2E test for environment activation through real shells.
#
# Usage, from the repository root with a built `rattler` on PATH:
#   pixi exec -s nushell -s fish -s zsh -- nu scripts/e2e/rattler-shell-activation.nu
#
# `rattler run` picks the activation shell from $SHELL, sources the prefix's
# activation scripts in it, and starts the command with the environment that
# activation produced. For each shell this checks that the variables the
# activation scripts set arrive in that command unchanged.
#
# On macOS, /bin/bash and /bin/zsh are protected by System Integrity
# Protection, which strips DYLD_* variables from every protected binary they
# start, such as /usr/bin/env. Activation must not lose them on the way. The
# command that reports the environment is this nushell, which is not protected.

let prefix = (mktemp --directory)
let activate_d = ($prefix | path join etc conda activate.d)
mkdir $activate_d

# Used by bash and zsh. Activation scripts are sourced into the shell that
# reads the environment afterwards, so the last two lines leave state behind
# that the environment dump has to tolerate.
r#'export DYLD_LIBRARY_PATH=/rattler-e2e/lib
export RATTLER_E2E_MULTILINE='first line
second = line with %s and \ and "quotes"'
IFS=:
printf() { :; }
'# | save ($activate_d | path join e2e.sh)

r#'set -gx DYLD_LIBRARY_PATH /rattler-e2e/lib
set -gx RATTLER_E2E_MULTILINE 'first line
second = line with %s and \\ and "quotes"'
function printf; end
'# | save ($activate_d | path join e2e.fish)

let expected = {
    CONDA_PREFIX: $prefix
    DYLD_LIBRARY_PATH: "/rattler-e2e/lib"
    RATTLER_E2E_MULTILINE: "first line\nsecond = line with %s and \\ and \"quotes\""
}

# Prefer the system shells: on macOS they are the SIP-protected ones.
def find-shell [name: string] {
    let system = $"/bin/($name)"
    if ($system | path exists) { $system } else { which $name | get 0.path }
}

let report = '$env | select --optional CONDA_PREFIX DYLD_LIBRARY_PATH RATTLER_E2E_MULTILINE | to json'

let failures = ["bash", "zsh", "fish"] | each {|name|
    let shell = (find-shell $name)
    print $"== ($shell)"
    let result = (with-env {SHELL: $shell} {
        ^rattler run --prefix $prefix $nu.current-exe --no-config-file --commands $report
    } | complete)
    let actual = if $result.exit_code == 0 { $result.stdout | from json } else { null }
    if $actual == $expected {
        print "PASS"
        null
    } else {
        print $"FAIL: exit code ($result.exit_code)"
        print $"expected: ($expected | to json)"
        print $"actual:   ($actual | to json)"
        print $result.stderr
        $shell
    }
} | compact

rm --recursive $prefix

if ($failures | is-not-empty) {
    print $"\nFailed shells: ($failures | str join ', ')"
    exit 1
}
