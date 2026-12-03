"""Synthetic holdout with 50 populated directories across ten top-level folders."""

import random


FOLDERS = (
    "Arts/Collaborations", "Arts/Conservatory/Strings", "Arts/Exhibition Loans",
    "Arts/Poster Proofs", "Arts/Studio Supplies",
    "City/Building Inspections", "City/Flood Map Drafts", "City/Permits/Café-LICENSE",
    "City/Road Closures", "City/Stormwater",
    "Community/Bylaws", "Community/Grant.Application", "Community/Security Badge Templates",
    "Community/Volunteer Hours", "Community/Youth Programs",
    "Events/Catering Quotes", "Events/Conference Logistics", "Events/Guest Lists",
    "Events/Lost and Found", "Events/Venue Floorplans",
    "Family/Garden Club", "Family/Legal Documents", "Family/Reunion Photos",
    "Family/School Forms", "Family/Tax Records",
    "Household/Appliance Manuals", "Household/Drawer 2", "Household/Internet Service",
    "Household/Pet_VACCINE", "Household/Utility Bills",
    "Office/Accounts Payable", "Office/Identity Documents", "Office/Quality Reviews",
    "Office/Shared/Incoming", "Office/Supplier Onboarding",
    "Personal/Archive/2026", "Personal/Household Lists", "Personal/Language Practice",
    "Personal/Running Logs", "Personal/Weekend Trips",
    "Tech/Build Notes", "Tech/Conference Talks", "Tech/Incident Reviews",
    "Tech/Laptop Returns", "Tech/Warranty Claim Samples",
    "Travel/Airline Miles", "Travel/Car Hire", "Travel/Ferry Crossings",
    "Travel/Lodging Options", "Travel/Visa Appointments",
)

# Folder labels range from query words with alternate spellings and separators to
# related concepts and generic filing locations. Each target has older or sample
# matches in two other branches, including plausible and unrelated locations.
CASES = (
    ("flood map", "City/Stormwater/Revised Flood Map - East Bank.pdf",
     "City/Flood Map Drafts/Draft Flood Map - East Bank.pdf",
     "Personal/Weekend Trips/Flood Map - Sample.pdf"),
    ("pet vaccine", "Household/Pet_VACCINE/Pet Vaccine Record - Miso.pdf",
     "Family/School Forms/Pet Vaccine Record - Sample.pdf",
     "Community/Volunteer Hours/Pet Vaccine Checklist - Old.pdf"),
    ("passport renewal", "Personal/Archive/2026/Passport Renewal Confirmation.pdf",
     "Office/Identity Documents/Passport Renewal Checklist.pdf",
     "Travel/Visa Appointments/Passport Renewal Form - Sample.pdf"),
    ("vendor invoice", "Office/Accounts Payable/May Vendor Invoice - Broadleaf.xlsx",
     "Office/Supplier Onboarding/Vendor Invoice - Sample.xlsx",
     "Arts/Studio Supplies/March Vendor Invoice - Broadleaf.xlsx"),
    ("cafe license", "City/Permits/Café-LICENSE/Cafe License - Signed.pdf",
     "City/Building Inspections/Cafe License - Draft.pdf",
     "Events/Catering Quotes/Cafe License - Sample.pdf"),
    ("warranty claim", "Household/Drawer 2/Kettle Warranty Claim.pdf",
     "Tech/Warranty Claim Samples/Warranty Claim - Example.pdf",
     "Household/Appliance Manuals/Washer Warranty Claim.pdf"),
    ("violin audition", "Arts/Conservatory/Strings/Violin Audition Results - Rios.pdf",
     "Arts/Collaborations/Violin Audition Results - Last Season.pdf",
     "Tech/Build Notes/Violin Audition - Sample.pdf"),
    ("security badge", "Office/Shared/Incoming/Collect Security Badge.pdf",
     "Community/Security Badge Templates/Security Badge - Sample.pdf",
     "Events/Conference Logistics/Security Badge Pickup - Old.pdf"),
    ("grant application", "Community/Grant.Application/Grant Application - Final.docx",
     "Community/Youth Programs/Grant Application - Draft.docx",
     "Arts/Exhibition Loans/Grant Application - Example.docx"),
    ("birth certificate", "Family/Legal Documents/Birth Certificate - Certified.pdf",
     "Office/Identity Documents/Birth Certificate - Sample.pdf",
     "Travel/Car Hire/Birth Certificate - Old.pdf"),
)


def fixture(files_per_folder):
    """Return sorted relative file paths and the fixed (query, target) pairs.

    Each leaf gets the same number of background files plus any named matches.
    With 1,000 background files per leaf, the fixture has 50,030 files and 64
    indexed directories, including ancestors of the populated directories.
    """
    rng = random.Random(64_761)
    subjects = ("checklist", "summary", "inventory", "revision", "reference", "attachments")
    extensions = ("csv", "docx", "jpg", "md", "pdf", "txt", "xlsx")
    paths = [f"{folder}/{rng.choice(subjects)}-{rng.randrange(2021, 2027)}-"
             f"{number:04d}.{rng.choice(extensions)}"
             for folder in FOLDERS for number in range(files_per_folder)]
    tasks = []
    for query, target, *distractors in CASES:
        tasks.append((query, target))
        paths.extend((target, *distractors))
    return sorted(paths), tasks
