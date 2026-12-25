#!/usr/bin/env python3
"""Writes src/phone/off_limits.txt: the iPhone apps that keep passwords or money, which the phone is never used for.

    python3 tools/phone/off_limits.py [FOLDER]

The apps of banks and wallets come from the public lists of the App Store: the hundred finance apps that are downloaded the
most in each of these countries. Of those, the ones that keep or move money by what their page says, and not the ones that only
write down expenses, insure or do the taxes. The lists change every day, so what was in the file stays in it.

With FOLDER, the lists that are there already are not asked for again.
"""

import json
import pathlib
import re
import sys
import unicodedata
import urllib.request

FILE = pathlib.Path(__file__).resolve().parents[2] / "src" / "phone" / "off_limits.txt"
COUNTRIES = "us es mx co ar cl pe br pt fr de it gb nl pl in jp ca au ch".split()
LIST = "https://itunes.apple.com/{}/rss/topfreeapplications/limit=100/genre=6015/json"

HEADER = """\
# The iPhone apps that keep passwords or money: the phone is never used for them. One identifier in each line.
# Written by tools/phone/off_limits.py from the public lists of the App Store. What is not here goes by its name (guard.rs).
"""

# Password managers, and the codes of the second step.
PASSWORDS = """
com.1password.1password com.agilebits.onepassword-ios com.apple.passwords com.8bit.bitwarden com.bitwarden.authenticator
me.proton.pass.ios me.proton.authenticator com.lastpass.ilastpass com.lastpass.authenticator d4d2433bgc
com.dashlane.dashlanephonefinal com.nordpass.ios.app.password.manager com.sibersystems.roboform in.sinew.walletx
com.keepassium.ios com.keepassium.ios.pro com.keepassium.intune com.markmcguill.strongbox com.markmcguill.strongbox.pro
com.kinevia.keepass de.pixel-paws.keepass-touch com.google.authenticator com.microsoft.azureauthenticator com.authy
com.twofas.org com.duosecurity.duomobile io.ente.auth com.2stable.2fa com.zoho.vault com.zoho.iamlogin com.mseven.msecure5
com.heavydutyapps.passiblepro com.symantec.nortonidsafe com.safeincloud.safe-in-cloud com.safeincloud.safe-in-cloud.free
datainherit com.galaxystudio.ipassword com.galaxystudio.ipassword2 com.apple.passbook
""".split()

# Of those that their page does not tell: a bank or a card that only says its name.
ALSO = """
com.neodigital.app com.takenos com.edwardjones.edwardjonesmobile ch.swisscard.mobile ch.corner.card.mobile.cornercard
fr.pixpay com.leetchi.app com.google.gwallet com.paywithfour com.truebill.truebillnative com.mollie.ios www.inbursa.com
fr.caisse-epargne.dem com.dotsafe.mcdp com.kambista.kambista org.myjar.jar pe.interbank.bie com.scotiabank.digitaltoken
""".split()

# They only tell how things are going.
NOT = "com.yahoo.finance com.investing.app com.splitwise.splitwisemobile".split()

# To keep money or to move it, as their pages say it.
MONEY = re.compile(
    r"\bbank|\bbanco|\bbanca\b|\bbancari|\bbanque|\bbancaire|\bbanc\b|sparkasse|neobank|caixa"
    r"|\bwallet|billetera|\bcartera|carteira|portefeuille|geldborse|portafoglio|monedero|portfel|portmonetka"
    r"|send(ing)? money|money transfer|transfer(ring)? (money|funds)|envia\w* (y recib\w* )?dinero|enviar dinheiro"
    r"|transferencia|transferir|virement|geld (senden|uberweisen|versturen|overmaken)|uberweis|overboek|bonific|przelew"
    r"|remittanc|remesa|invia\w* denaro|envoy\w* de l.argent"
    r"|debit card|credit card|kreditkarte|tarjeta|cartao|cartoes|carte (bancaire|virtuelle|de credit|prepayee)"
    r"|carta (di credito|prepagata|di debito)|\bkarta|creditcard|betaalpas"
    r"|crypto|bitcoin|ethereum|criptomoned|krypto"
    r"|stock trading|trade stocks|buy (and sell )?stocks|broker|\btrading\b|\bforex\b|\bcfds?\b|\betfs?\b|\binvest|\binversi"
    r"|cash advance|\bloans?\b|prestamo|emprestimo|\bpret\b|prestiti|pozyczk|kredit|\bcredito\b|lening"
    r"|\bupi\b|\bpix\b|bizum|zelle|venmo|\bblik\b|tikkie|mobile payment|pay (bills|friends|with)|pagos|recarga|bezahl"
    r"|\bbetalen|pagamento|\bpayments?\b|prepaid|prepago|top.?up|e-money|electronic money"
    r"|銀行|送金|決済|支払|振込|証券|投資|クレジットカード|電子マネー|ウォレット|暗号資産|口座|ローン|ペイ"
)

# To write down, to work out or to insure, as their names say it.
NO_MONEY = re.compile(
    r"budget|expense|gastos|spending|money manager|haushaltsbuch|ausgaben|kosten|depenses|spese|wydatk|orcamento|financeiro"
    r"|\bsplit|tricount|dividir|partager|teilen|家計簿"
    r"|insurance|\bseguro|versicherung|assurance|assicura|verzeker|ubezpiecz|保険"
    r"|\btax|impuesto|imposto|steuer|impot|\btasse\b|belasting|podatk|確定申告|hacienda"
    r"|convert|conversor|exchange rate|tipo de cambio|kurs|rechner|przelicznik|cotizacion|calcul"
    r"|receipt|recibo|invoice|factura|rechnung|scanner|payslip|nomina|payroll|gehalt|pension|retraite|epargne"
)


def plain(text):
    text = unicodedata.normalize("NFKD", text.lower())
    return "".join(c for c in text if not unicodedata.combining(c))


def fetch(country, folder):
    kept = folder and folder / f"fin-{country}.json"
    if kept and kept.exists():
        return json.loads(kept.read_text())
    with urllib.request.urlopen(LIST.format(country), timeout=30) as answer:
        return json.load(answer)


def keeps_money(name, page):
    told = len({m.group(0) for m in MONEY.finditer(plain(f"{name} . {page}"))})
    return told >= (4 if NO_MONEY.search(plain(name)) else 1)


def written():
    if not FILE.exists():
        return set()
    return {line for line in FILE.read_text().splitlines() if line and not line.startswith("#")}


def main():
    folder = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    apps, before = {}, written()
    for country in COUNTRIES:
        for app in fetch(country, folder)["feed"].get("entry", []):
            which = app["id"]["attributes"]["im:bundleId"].lower()
            page = app.get("summary", {}).get("label", "")[:1500]
            apps[which] = apps.get(which, False) or keeps_money(app["im:name"]["label"], page)
    found = {which for which, keeps in apps.items() if keeps}
    all_of_them = (before | found | set(PASSWORDS) | set(ALSO)) - set(NOT)
    FILE.write_text(HEADER + "\n".join(sorted(all_of_them)) + "\n")
    print(f"{len(apps)} finance apps, {len(found)} keep money; {len(all_of_them)} written, {len(all_of_them - before)} new")


if __name__ == "__main__":
    main()
