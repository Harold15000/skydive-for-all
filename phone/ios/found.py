#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""What the tools of Apple write, made plain for `start`, which is who runs this.

  found.py teams          the teams that can sign, out of what `defaults export com.apple.dt.Xcode -` gives in the standard input: a line for
                          each one, with its identifier and its name
  found.py phones FILE    the iPhones on a cable, out of what `devicectl list devices` leaves in that file: a line for each one, with its
                          identifier, what it lacks in the words of Xcode, or `nothing`, and its name
  found.py apps FILE      the apps that a person can open, out of what `devicectl device info apps` leaves in that file: in JSON, for the link
  found.py process FILE   the number of the program that `devicectl device process launch` has started, out of what it leaves in that file

Apple documents none of these names. They are the ones that other projects read, and have not been tried with a real iPhone."""

import json
import plistlib
import sys


def find(inside, name):
    """What is called so, the least deep that there is: Apple is moving all that it says of a device to another place."""
    level = [inside]
    while level:
        for one in level:
            if name in one:
                return one[name]
        level = [value for one in level for value in one.values() if isinstance(value, dict)]
    return None


def teams(said):
    """Xcode keeps, for each account, a list of teams. Until version 15, under another name."""
    accounts = said.get("IDEProvisioningTeamByIdentifier") or said.get("IDEProvisioningTeams") or {}
    all_of_them = [team for account in accounts.values() for team in account]
    for team, name in sorted({team["teamID"]: team.get("teamName", "") for team in all_of_them}.items()):
        print(team, name, sep="\t")


def phones(said):
    for device in said["result"]["devices"]:
        if find(device, "deviceType") != "iPhone" or find(device, "transportType") != "wired":
            continue
        lacks = "nothing"
        if find(device, "pairingState") == "unpaired":
            lacks = "not paired"
        elif find(device, "developerModeStatus") == "disabled":
            lacks = "Developer Mode disabled"
        print(find(device, "udid"), lacks, find(device, "name"), sep="\t")


def apps(said):
    def opens(app):
        return app.get("name") and not (app.get("hidden") or app.get("appClip") or app["bundleIdentifier"].endswith(".xctrunner"))

    print(json.dumps([{"id": app["bundleIdentifier"], "name": app["name"]} for app in said["result"]["apps"] if opens(app)]))


def process(said):
    print(int(find(said, "processIdentifier")))


if __name__ == "__main__":
    if sys.argv[1] == "teams":
        teams(plistlib.loads(sys.stdin.buffer.read()))
    else:
        with open(sys.argv[2], "rb") as file:
            {"phones": phones, "apps": apps, "process": process}[sys.argv[1]](json.load(file))
