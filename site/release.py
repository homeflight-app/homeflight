"""What build.py puts in place of the REPLACE_ placeholders, from a private file like values.example.json.

The file says each thing once, without language; the words around it (months, countries, "days") are the
`release.` keys of text/<lang>.json. Only `safeguards` is written in every language in the file itself.
"""

from datetime import date


# Before the seller's tax number, the same word in every language: it is a Spanish number.
TAX_LABEL = "NIF"


def day(iso, text):
    when = date.fromisoformat(iso)
    number = text["release.first_day"] if when.day == 1 else when.day
    return text["release.date"].format(day=number, month=text["release.months"][when.month - 1], year=when.year)


def length(number, words):
    if number < 2:
        raise ValueError("a period is of two days or months, or more: the words are in the plural")
    return words.format(n=number)


def texts(values, text, lang):
    """Each placeholder of the privacy page and the terms, in one language."""
    seller, countries = values["seller"], text["release.countries"]
    who = [seller["name"], f"{seller['address']} ({countries[seller['country']]})", seller["email"]]
    if values.get("seller_tax_id"):
        who.insert(1, f"{TAX_LABEL} {values['seller_tax_id']}")
    return {
        "REPLACE_DATE": day(values["date"], text),
        "REPLACE_SELLER_ADDRESS_EMAIL": ", ".join(who),
        "REPLACE_HOST_AND_COUNTRY": f"{countries[values['host_country']]} ({values['host']})",
        "REPLACE_SAFEGUARDS": values["safeguards"][lang],
        "REPLACE_PERIOD_MAIL": length(values["mail_months"], text["release.many_months"]),
        "REPLACE_PERIOD_COMPLAINTS": length(values["complaints_days"], text["release.days"]),
        "REPLACE_PERIOD_NOTICE": length(values["notice_months"], text["release.many_months"]),
        "REPLACE_AGE_18": str(values["age"]),
        "REPLACE_COMPLAINTS_EMAIL": values["complaints_email"],
        "REPLACE_COUNTRY": countries[seller["country"]],
    }


def app_ids(values):
    """The placeholders of .well-known; several certificates go one after another in the JSON list."""
    return {
        "REPLACE_TEAM_ID": values["apple_team_id"],
        "REPLACE_CERTIFICATE_SHA256": '", "'.join(values["android_certificates"]),
    }


def fill(value, words):
    """`value`, a text or lists and objects of texts, with each placeholder replaced; no draft line is published."""
    if isinstance(value, dict):
        return {key: "" if key.endswith(".draft") else fill(item, words) for key, item in value.items()}
    if isinstance(value, list):
        return [fill(item, words) for item in value]
    if isinstance(value, str):
        for name, word in words.items():
            value = value.replace(name, word)
    return value
