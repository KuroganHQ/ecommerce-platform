use crate::list_export::{Words, words};

pub(super) const DEEDS: &[(&str, Words)] = &[
    (
        "order.address_changed",
        words(
            "Změněna doručovací adresa objednávky",
            "Zmenená doručovacia adresa objednávky",
            "Changed the delivery address of order",
        ),
    ),
    (
        "order.items_changed",
        words(
            "Změněny položky objednávky",
            "Zmenené položky objednávky",
            "Changed the items of order",
        ),
    ),
    (
        "order.change_dropped",
        words(
            "Zahozena nezaplacená změna objednávky",
            "Zahodená nezaplatená zmena objednávky",
            "Dropped the unpaid change of order",
        ),
    ),
    (
        "order.change_expired",
        words(
            "Vypršela nezaplacená změna objednávky",
            "Vypršala nezaplatená zmena objednávky",
            "Time ran out for the unpaid change of order",
        ),
    ),
    (
        "order.change_waiting",
        words(
            "Vyžádán doplatek za změnu objednávky",
            "Vyžiadaný doplatok za zmenu objednávky",
            "Asked for the extra payment for a change of order",
        ),
    ),
    (
        "order.cancelled",
        words(
            "Zrušena objednávka",
            "Zrušená objednávka",
            "Cancelled order",
        ),
    ),
    (
        "order.cod_collected",
        words(
            "Zaznamenáno vybrání dobírky u objednávky",
            "Zaznamenané vybratie dobierky pri objednávke",
            "Recorded cash on delivery as collected for order",
        ),
    ),
    (
        "order.cod_delivered",
        words(
            "Zaznamenáno doručení zásilky u objednávky",
            "Zaznamenané doručenie zásielky pri objednávke",
            "Recorded the parcel as delivered for order",
        ),
    ),
    (
        "order.cod_remitted",
        words(
            "Zaznamenáno vyplacení dobírky u objednávky",
            "Zaznamenané vyplatenie dobierky pri objednávke",
            "Recorded the cash-on-delivery payout for order",
        ),
    ),
    (
        "order.created",
        words(
            "Vytvořena objednávka",
            "Vytvorená objednávka",
            "Created order",
        ),
    ),
    (
        "order.exception_resolved",
        words(
            "Vyřízen problém s platbou objednávky",
            "Vyriešený problém s platbou objednávky",
            "Settled the payment problem of order",
        ),
    ),
    (
        "order.exported",
        words(
            "Staženy objednávky",
            "Stiahnuté objednávky",
            "Downloaded orders",
        ),
    ),
    (
        "refund.created",
        words(
            "Zadáno vrácení peněz za objednávku",
            "Zadané vrátenie peňazí za objednávku",
            "Entered a refund for order",
        ),
    ),
    (
        "invoice.exported",
        words(
            "Staženy doklady pro POHODU",
            "Stiahnuté doklady pre POHODU",
            "Downloaded documents for POHODA",
        ),
    ),
    (
        "withdrawal.exported",
        words(
            "Stažena tabulka odstoupení",
            "Stiahnutá tabuľka odstúpení",
            "Downloaded a table of withdrawals",
        ),
    ),
    (
        "withdrawal.goods_received",
        words(
            "Potvrzeno přijetí vráceného zboží z objednávky",
            "Potvrdené prijatie vráteného tovaru z objednávky",
            "Confirmed the returned goods arrived for order",
        ),
    ),
    (
        "cod_report.imported",
        words(
            "Importován přehled dobírek",
            "Importovaný prehľad dobierok",
            "Imported a cash-on-delivery report",
        ),
    ),
    (
        "bank_statement.imported",
        words(
            "Importován bankovní výpis",
            "Importovaný bankový výpis",
            "Imported a bank statement",
        ),
    ),
    (
        "bank_transaction.exported",
        words(
            "Stažena tabulka bankovních transakcí",
            "Stiahnutá tabuľka bankových transakcií",
            "Downloaded a table of bank transactions",
        ),
    ),
    (
        "bank_transaction.assigned",
        words(
            "Přiřazena bankovní platba k objednávce",
            "Priradená banková platba k objednávke",
            "Assigned a bank payment to an order",
        ),
    ),
    (
        "bank_transaction.resolved",
        words(
            "Ručně vyřízena bankovní platba",
            "Ručne vybavená banková platba",
            "Settled a bank payment by hand",
        ),
    ),
    (
        "product.created",
        words("Vytvořen produkt", "Vytvorený produkt", "Created product"),
    ),
    (
        "product.updated",
        words("Upraven produkt", "Upravený produkt", "Changed product"),
    ),
    (
        "product.deleted",
        words("Smazán produkt", "Zmazaný produkt", "Deleted product"),
    ),
    (
        "product.exported",
        words(
            "Stažena tabulka produktů",
            "Stiahnutá tabuľka produktov",
            "Downloaded a table of products",
        ),
    ),
    (
        "category.created",
        words(
            "Vytvořena kategorie",
            "Vytvorená kategória",
            "Created category",
        ),
    ),
    (
        "category.updated",
        words(
            "Upravena kategorie",
            "Upravená kategória",
            "Changed category",
        ),
    ),
    (
        "category.moved",
        words(
            "Přesunuta kategorie",
            "Presunutá kategória",
            "Moved category",
        ),
    ),
    (
        "category.deleted",
        words("Smazána kategorie", "Zmazaná kategória", "Deleted category"),
    ),
    (
        "collection.created",
        words(
            "Vytvořena kolekce",
            "Vytvorená kolekcia",
            "Created collection",
        ),
    ),
    (
        "collection.updated",
        words(
            "Upravena kolekce",
            "Upravená kolekcia",
            "Changed collection",
        ),
    ),
    (
        "collection.deleted",
        words("Smazána kolekce", "Zmazaná kolekcia", "Deleted collection"),
    ),
    (
        "parameter.created",
        words(
            "Vytvořen parametr",
            "Vytvorený parameter",
            "Created parameter",
        ),
    ),
    (
        "parameter.updated",
        words(
            "Upraven parametr",
            "Upravený parameter",
            "Changed parameter",
        ),
    ),
    (
        "parameter.deleted",
        words("Smazán parametr", "Zmazaný parameter", "Deleted parameter"),
    ),
    (
        "inventory.adjusted",
        words(
            "Změněn počet kusů skladem:",
            "Zmenený počet kusov na sklade:",
            "Changed the stock of",
        ),
    ),
    (
        "inventory.settings_updated",
        words(
            "Změněno sledování skladu:",
            "Zmenené sledovanie skladu:",
            "Changed the stock settings of",
        ),
    ),
    (
        "inventory.exported",
        words(
            "Stažena tabulka skladu",
            "Stiahnutá tabuľka skladu",
            "Downloaded a table of stock",
        ),
    ),
    (
        "asset.created",
        words(
            "Zahájeno nahrávání obrázku",
            "Začaté nahrávanie obrázka",
            "Started uploading image",
        ),
    ),
    (
        "asset.completed",
        words("Nahrán obrázek", "Nahraný obrázok", "Uploaded image"),
    ),
    (
        "asset.imported",
        words(
            "Importován obrázek",
            "Importovaný obrázok",
            "Imported image",
        ),
    ),
    (
        "asset.retried",
        words(
            "Vyžádáno nové zpracování obrázku",
            "Vyžiadané nové spracovanie obrázka",
            "Asked to process image again",
        ),
    ),
    (
        "asset.deleted",
        words("Smazán obrázek", "Zmazaný obrázok", "Deleted image"),
    ),
    (
        "segment.create",
        words("Vytvořen segment", "Vytvorený segment", "Created segment"),
    ),
    (
        "segment.update",
        words("Upraven segment", "Upravený segment", "Changed segment"),
    ),
    (
        "segment.delete",
        words("Smazán segment", "Zmazaný segment", "Deleted a segment"),
    ),
    (
        "customer.exported",
        words(
            "Stažena tabulka zákazníků",
            "Stiahnutá tabuľka zákazníkov",
            "Downloaded a table of customers",
        ),
    ),
    (
        "subscriber.unsubscribe",
        words(
            "Odhlášen odběratel newsletteru",
            "Odhlásený odberateľ newslettera",
            "Unsubscribed a person from the newsletter",
        ),
    ),
    (
        "subscriber.export",
        words(
            "Stažen seznam odběratelů",
            "Stiahnutý zoznam odberateľov",
            "Downloaded the list of subscribers",
        ),
    ),
    (
        "privacy.accessed",
        words(
            "Staženy osobní údaje jedné osoby",
            "Stiahnuté osobné údaje jednej osoby",
            "Downloaded the personal data of one person",
        ),
    ),
    (
        "privacy.erased",
        words(
            "Vymazány osobní údaje jedné osoby",
            "Vymazané osobné údaje jednej osoby",
            "Erased the personal data of one person",
        ),
    ),
    (
        "campaign.create",
        words("Vytvořena kampaň", "Vytvorená kampaň", "Created campaign"),
    ),
    (
        "campaign.update",
        words("Upravena kampaň", "Upravená kampaň", "Changed campaign"),
    ),
    (
        "campaign.delete",
        words("Smazána kampaň", "Zmazaná kampaň", "Deleted a campaign"),
    ),
    (
        "campaign.schedule",
        words(
            "Naplánována kampaň",
            "Naplánovaná kampaň",
            "Scheduled campaign",
        ),
    ),
    (
        "campaign.cancel",
        words("Zastavena kampaň", "Zastavená kampaň", "Stopped campaign"),
    ),
    (
        "campaign.test_send",
        words(
            "Vyžádán zkušební e-mail kampaně",
            "Vyžiadaný skúšobný e-mail kampane",
            "Asked for a test email of campaign",
        ),
    ),
    (
        "flows.configured",
        words(
            "Upraven automatický e-mail",
            "Upravený automatický e-mail",
            "Changed automated email",
        ),
    ),
    (
        "flows.run_cancelled",
        words(
            "Zastaveny automatické e-maily pro jednu osobu",
            "Zastavené automatické e-maily pre jednu osobu",
            "Stopped automated emails for one person",
        ),
    ),
    (
        "review.exported",
        words(
            "Stažena tabulka recenzí",
            "Stiahnutá tabuľka recenzií",
            "Downloaded a table of reviews",
        ),
    ),
    (
        "review.moderated",
        words(
            "Změněn stav recenze produktu",
            "Zmenený stav recenzie produktu",
            "Changed the state of a review of",
        ),
    ),
    (
        "review.replied",
        words(
            "Odpovězeno na recenzi produktu",
            "Odpoveď na recenziu produktu",
            "Replied to a review of",
        ),
    ),
    (
        "review.reply_removed",
        words(
            "Odstraněna odpověď na recenzi produktu",
            "Odstránená odpoveď na recenziu produktu",
            "Removed the reply to a review of",
        ),
    ),
    (
        "coupon.exported",
        words(
            "Stažena tabulka kupónů",
            "Stiahnutá tabuľka kupónov",
            "Downloaded a table of coupons",
        ),
    ),
    (
        "coupon.created",
        words("Vytvořen kupón", "Vytvorený kupón", "Created coupon"),
    ),
    (
        "coupon.updated",
        words("Upraven kupón", "Upravený kupón", "Changed coupon"),
    ),
    (
        "coupon.deleted",
        words("Smazán kupón", "Zmazaný kupón", "Deleted coupon"),
    ),
    (
        "sale.exported",
        words(
            "Stažena tabulka akcí",
            "Stiahnutá tabuľka akcií",
            "Downloaded a table of sales",
        ),
    ),
    (
        "sale.created",
        words("Vytvořena akce", "Vytvorená akcia", "Created sale"),
    ),
    (
        "sale.updated",
        words("Upravena akce", "Upravená akcia", "Changed sale"),
    ),
    (
        "sale.deleted",
        words("Smazána akce", "Zmazaná akcia", "Deleted sale"),
    ),
    (
        "price_list.created",
        words("Vytvořen ceník", "Vytvorený cenník", "Created price list"),
    ),
    (
        "price_list.updated",
        words("Upraven ceník", "Upravený cenník", "Changed price list"),
    ),
    (
        "variant_prices.upserted",
        words(
            "Změněny ceny v ceníku",
            "Zmenené ceny v cenníku",
            "Changed prices in price list",
        ),
    ),
    (
        "variant_price.deleted",
        words(
            "Odebrána cena z ceníku",
            "Odobratá cena z cenníka",
            "Removed a price from price list",
        ),
    ),
    (
        "theme.published",
        words(
            "Zveřejněn vzhled obchodu,",
            "Zverejnený vzhľad obchodu,",
            "Published the shop's look,",
        ),
    ),
    (
        "theme.rolled_back",
        words(
            "Obnoven dřívější vzhled obchodu,",
            "Obnovený skorší vzhľad obchodu,",
            "Returned to an earlier look of the shop,",
        ),
    ),
    (
        "theme.revision_created",
        words(
            "Uložen nový vzhled obchodu,",
            "Uložený nový vzhľad obchodu,",
            "Saved a new look of the shop,",
        ),
    ),
    (
        "theme.github_connected",
        words(
            "Vzhled obchodu propojen s repozitářem na GitHubu",
            "Vzhľad obchodu prepojený s repozitárom na GitHube",
            "Connected the shop's look to the GitHub repository",
        ),
    ),
    (
        "theme.github_disconnected",
        words(
            "Vzhled obchodu odpojen od repozitáře na GitHubu",
            "Vzhľad obchodu odpojený od repozitára na GitHube",
            "Disconnected the shop's look from the GitHub repository",
        ),
    ),
    (
        "theme.ai_run_started",
        words(
            "Zadána změna vzhledu obchodu pomocí AI",
            "Zadaná zmena vzhľadu obchodu pomocou AI",
            "Asked AI to change the shop's look",
        ),
    ),
    (
        "theme.ai_run_accepted",
        words(
            "Přijat vzhled navržený AI",
            "Prijatý vzhľad navrhnutý AI",
            "Accepted the look AI made",
        ),
    ),
    (
        "theme.ai_run_cancelled",
        words(
            "Zastavena změna vzhledu pomocí AI",
            "Zastavená zmena vzhľadu pomocou AI",
            "Stopped the look change by AI",
        ),
    ),
    (
        "theme.ai_run_discarded",
        words(
            "Zahozen vzhled navržený AI",
            "Zahodený vzhľad navrhnutý AI",
            "Discarded the look AI made",
        ),
    ),
    (
        "page.created",
        words("Vytvořena stránka", "Vytvorená stránka", "Created page"),
    ),
    (
        "page.updated",
        words("Upravena stránka", "Upravená stránka", "Changed page"),
    ),
    (
        "page.deleted",
        words("Smazána stránka", "Zmazaná stránka", "Deleted page"),
    ),
    (
        "page.published",
        words("Zveřejněna stránka", "Zverejnená stránka", "Published page"),
    ),
    (
        "page.restored",
        words(
            "Vrácena starší podoba stránky",
            "Vrátená staršia podoba stránky",
            "Put back an earlier page",
        ),
    ),
    (
        "page.taken_down",
        words(
            "Stažena z obchodu stránka",
            "Stiahnutá z obchodu stránka",
            "Unpublished page",
        ),
    ),
    (
        "menu.saved",
        words(
            "Upraveno menu obchodu",
            "Upravené menu obchodu",
            "Changed a menu of the shop",
        ),
    ),
    (
        "menu.deleted",
        words(
            "Smazáno menu obchodu",
            "Zmazané menu obchodu",
            "Deleted a menu of the shop",
        ),
    ),
    (
        "redirect.created",
        words(
            "Vytvořeno přesměrování z adresy",
            "Vytvorené presmerovanie z adresy",
            "Created the redirect from",
        ),
    ),
    (
        "redirect.updated",
        words(
            "Upraveno přesměrování z adresy",
            "Upravené presmerovanie z adresy",
            "Changed the redirect from",
        ),
    ),
    (
        "redirect.deleted",
        words(
            "Smazáno přesměrování z adresy",
            "Zmazané presmerovanie z adresy",
            "Deleted the redirect from",
        ),
    ),
    (
        "search.synonyms_updated",
        words(
            "Upravena synonyma pro vyhledávání",
            "Upravené synonymá pre vyhľadávanie",
            "Changed the search synonyms",
        ),
    ),
    (
        "search.rebuild_requested",
        words(
            "Vyžádáno nové sestavení vyhledávání",
            "Vyžiadané nové zostavenie vyhľadávania",
            "Asked to build the product search again",
        ),
    ),
    (
        "recommendations.settings_updated",
        words(
            "Upraveno doporučování produktů",
            "Upravené odporúčanie produktov",
            "Changed the product recommendations",
        ),
    ),
    (
        "experiment.created",
        words(
            "Připraven A/B test",
            "Pripravený A/B test",
            "Prepared A/B test",
        ),
    ),
    (
        "experiment.started",
        words("Spuštěn A/B test", "Spustený A/B test", "Started A/B test"),
    ),
    (
        "experiment.stopped",
        words("Ukončen A/B test", "Ukončený A/B test", "Ended A/B test"),
    ),
    (
        "experiment.promoted",
        words(
            "Převzata nová verze z A/B testu",
            "Prevzatá nová verzia z A/B testu",
            "Took over the new version from A/B test",
        ),
    ),
    (
        "insight.dismissed",
        words("Skryt postřeh", "Skrytý postreh", "Dismissed an insight"),
    ),
    (
        "insight.reopened",
        words(
            "Znovu zobrazen skrytý postřeh",
            "Znova zobrazený skrytý postreh",
            "Showed a dismissed insight again",
        ),
    ),
    (
        "tenant.created",
        words("Založen obchod", "Založený obchod", "Created the shop"),
    ),
    (
        "market.created",
        words("Vytvořen trh", "Vytvorený trh", "Created market"),
    ),
    (
        "market.updated",
        words("Upraven trh", "Upravený trh", "Changed market"),
    ),
    (
        "domain.added",
        words(
            "Přidána webová adresa",
            "Pridaná webová adresa",
            "Added web address",
        ),
    ),
    (
        "domain.verified",
        words(
            "Ověřeno vlastnictví webové adresy",
            "Overené vlastníctvo webovej adresy",
            "Verified the ownership of web address",
        ),
    ),
    (
        "domain.made_main",
        words(
            "Nastavena hlavní webová adresa",
            "Nastavená hlavná webová adresa",
            "Made this the main web address",
        ),
    ),
    (
        "domain.removed",
        words(
            "Odebrána webová adresa",
            "Odobratá webová adresa",
            "Removed web address",
        ),
    ),
    (
        "checkout_origin.history_recorded",
        words(
            "Potvrzena historie webové adresy",
            "Potvrdená história webovej adresy",
            "Confirmed the history of web address",
        ),
    ),
    (
        "checkout_origin.mode_switched",
        words(
            "Změněna adresa pokladny pro",
            "Zmenená adresa pokladne pre",
            "Changed the checkout address for",
        ),
    ),
    (
        "storefront_token.rotated",
        words(
            "Vyměněn přístupový klíč webu obchodu",
            "Vymenený prístupový kľúč webu obchodu",
            "Replaced the access key of the shop's website",
        ),
    ),
    (
        "legal_entity.updated",
        words(
            "Upraveny údaje o firmě",
            "Upravené údaje o firme",
            "Changed the company details",
        ),
    ),
    (
        "tax_profile.updated",
        words(
            "Upraveno nastavení daní",
            "Upravené nastavenie daní",
            "Changed the tax settings",
        ),
    ),
    (
        "payment_method.configured",
        words(
            "Upravena platební metoda",
            "Upravená platobná metóda",
            "Changed payment method",
        ),
    ),
    (
        "bank_account.configured",
        words(
            "Upraven bankovní účet",
            "Upravený bankový účet",
            "Changed the bank account",
        ),
    ),
    (
        "stripe_account.created",
        words(
            "Zahájeno připojení ke Stripe",
            "Začaté pripojenie k Stripe",
            "Started connecting Stripe",
        ),
    ),
    (
        "stripe_account.updated",
        words(
            "Aktualizován stav plateb kartou",
            "Aktualizovaný stav platieb kartou",
            "Updated the state of card payments",
        ),
    ),
    (
        "shipping_method.created",
        words(
            "Vytvořen způsob dopravy",
            "Vytvorený spôsob dopravy",
            "Created shipping method",
        ),
    ),
    (
        "shipping_method.updated",
        words(
            "Upraven způsob dopravy",
            "Upravený spôsob dopravy",
            "Changed shipping method",
        ),
    ),
    (
        "shipping_method.deleted",
        words(
            "Smazán způsob dopravy",
            "Zmazaný spôsob dopravy",
            "Deleted shipping method",
        ),
    ),
    (
        "shipping_method.counter_recording_confirmed",
        words(
            "Potvrzeno, že obchod sám eviduje platby na výdejním místě, u způsobu dopravy",
            "Potvrdené, že obchod sám eviduje platby na výdajnom mieste, pri spôsobe dopravy",
            "Confirmed that the shop itself records counter payments for shipping method",
        ),
    ),
    (
        "dispatch_calendar.updated",
        words(
            "Upraveny dny odesílání",
            "Upravené dni odosielania",
            "Changed the dispatch days",
        ),
    ),
    (
        "carrier_account.updated",
        words(
            "Upraveno propojení s dopravcem",
            "Upravené prepojenie s dopravcom",
            "Changed the connection to carrier",
        ),
    ),
    (
        "carrier_account.removed",
        words(
            "Zrušeno propojení s dopravcem",
            "Zrušené prepojenie s dopravcom",
            "Removed the connection to carrier",
        ),
    ),
    (
        "carrier_account.switched_on",
        words("Zapnut dopravce", "Zapnutý dopravca", "Switched on carrier"),
    ),
    (
        "carrier_account.switched_off",
        words(
            "Vypnut dopravce",
            "Vypnutý dopravca",
            "Switched off carrier",
        ),
    ),
    (
        "brand.name_updated",
        words(
            "Změněn název obchodu",
            "Zmenený názov obchodu",
            "Changed the name of the shop",
        ),
    ),
    (
        "assistant_access.updated",
        words(
            "Změněn přístup nákupních asistentů",
            "Zmenený prístup nákupných asistentov",
            "Changed the access of shopping assistants",
        ),
    ),
    (
        "google_sign_in.updated",
        words(
            "Změněno přihlašování zákazníků přes Google",
            "Zmenené prihlasovanie zákazníkov cez Google",
            "Changed customers' sign-in with Google",
        ),
    ),
    (
        "email_branding.update",
        words(
            "Změněno logo obchodu",
            "Zmenené logo obchodu",
            "Changed the shop's logo",
        ),
    ),
    (
        "email_text.update",
        words(
            "Upraven text e-mailu",
            "Upravený text e-mailu",
            "Changed the text of email",
        ),
    ),
    (
        "email_suppression.add",
        words(
            "Zablokována e-mailová adresa",
            "Zablokovaná e-mailová adresa",
            "Blocked email address",
        ),
    ),
    (
        "email_suppression.remove",
        words(
            "Odblokována e-mailová adresa",
            "Odblokovaná e-mailová adresa",
            "Unblocked email address",
        ),
    ),
    (
        "ad_platform.updated",
        words(
            "Upraveno reklamní měření pro",
            "Upravené reklamné meranie pre",
            "Changed ad tracking for",
        ),
    ),
    (
        "ecomail.updated",
        words(
            "Změněno propojení s Ecomailem",
            "Zmenené prepojenie s Ecomailom",
            "Changed the connection to Ecomail",
        ),
    ),
    (
        "ecomail.removed",
        words(
            "Ukončeno propojení s Ecomailem",
            "Ukončené prepojenie s Ecomailom",
            "Ended the connection to Ecomail",
        ),
    ),
    (
        "ecomail.done_by_hand",
        words(
            "Potvrzeno ruční odebrání v Ecomailu",
            "Potvrdené ručné odobratie v Ecomaile",
            "Confirmed a removal by hand at Ecomail",
        ),
    ),
    (
        "heureka_account.updated",
        words(
            "Upraveny dotazníky spokojenosti pro",
            "Upravené dotazníky spokojnosti pre",
            "Changed review questionnaires for",
        ),
    ),
    (
        "search_console.connected",
        words(
            "Připojen Google Search Console",
            "Pripojený Google Search Console",
            "Connected Google Search Console",
        ),
    ),
    (
        "search_console.disconnected",
        words(
            "Odpojen Google Search Console",
            "Odpojený Google Search Console",
            "Disconnected Google Search Console",
        ),
    ),
    (
        "webhook.created",
        words("Vytvořen webhook", "Vytvorený webhook", "Created webhook"),
    ),
    (
        "webhook.updated",
        words("Upraven webhook", "Upravený webhook", "Changed webhook"),
    ),
    (
        "webhook.deleted",
        words("Smazán webhook", "Zmazaný webhook", "Deleted webhook"),
    ),
    (
        "webhook.secret_rotated",
        words(
            "Vyměněn tajný klíč webhooku",
            "Vymenený tajný kľúč webhooku",
            "Replaced the secret of webhook",
        ),
    ),
    (
        "webhook.redelivered",
        words(
            "Vyžádáno nové odeslání zprávy webhooku",
            "Vyžiadané nové odoslanie správy webhooku",
            "Asked to send a webhook message again",
        ),
    ),
    (
        "api_key.created",
        words("Vytvořen API klíč", "Vytvorený API kľúč", "Created API key"),
    ),
    (
        "api_key.revoked",
        words("Zrušen API klíč", "Zrušený API kľúč", "Revoked API key"),
    ),
    (
        "app.registered",
        words(
            "Zaregistrována aplikace",
            "Zaregistrovaná aplikácia",
            "Registered app",
        ),
    ),
    (
        "app.updated",
        words("Upravena aplikace", "Upravená aplikácia", "Changed app"),
    ),
    (
        "app.submitted",
        words(
            "Odeslána ke schválení aplikace",
            "Odoslaná na schválenie aplikácia",
            "Sent for approval app",
        ),
    ),
    (
        "app.secret_replaced",
        words(
            "Vyměněno tajemství aplikace",
            "Vymenené tajomstvo aplikácie",
            "Replaced a secret of app",
        ),
    ),
    (
        "app.listed",
        words(
            "Zařazena do katalogu aplikace",
            "Zaradená do katalógu aplikácia",
            "Put into the catalog app",
        ),
    ),
    (
        "app.returned",
        words(
            "Vrácena k úpravě aplikace",
            "Vrátená na úpravu aplikácia",
            "Sent back for changes app",
        ),
    ),
    (
        "app.suspended",
        words(
            "Pozastavena aplikace",
            "Pozastavená aplikácia",
            "Suspended app",
        ),
    ),
    (
        "app.allowed_again",
        words(
            "Znovu povolena aplikace",
            "Znova povolená aplikácia",
            "Allowed again app",
        ),
    ),
    (
        "app.installed",
        words(
            "Nainstalována aplikace",
            "Nainštalovaná aplikácia",
            "Installed app",
        ),
    ),
    (
        "app.reconnected",
        words(
            "Znovu připojena aplikace",
            "Znova pripojená aplikácia",
            "Connected again app",
        ),
    ),
    (
        "app.uninstalled",
        words(
            "Odinstalována aplikace",
            "Odinštalovaná aplikácia",
            "Uninstalled app",
        ),
    ),
    (
        "staff.invited",
        words(
            "Pozván člen týmu",
            "Pozvaný člen tímu",
            "Invited team member",
        ),
    ),
    (
        "staff.role_changed",
        words(
            "Změněna role člena týmu",
            "Zmenená rola člena tímu",
            "Changed the role of team member",
        ),
    ),
    (
        "staff.removed",
        words(
            "Odebrán člen týmu",
            "Odobratý člen tímu",
            "Removed team member",
        ),
    ),
    (
        "staff.emails_changed",
        words(
            "Změněny e-maily člena týmu",
            "Zmenené e-maily člena tímu",
            "Changed the emails of team member",
        ),
    ),
    (
        "staff.low_stock_limit_changed",
        words(
            "Změněn limit docházejícího zboží",
            "Zmenený limit dochádzajúceho tovaru",
            "Changed the low-stock limit",
        ),
    ),
    (
        "import.created",
        words(
            "Zahájen import z",
            "Začatý import z",
            "Started an import from",
        ),
    ),
    (
        "import.analyze",
        words(
            "Vyžádána kontrola dat importu",
            "Vyžiadaná kontrola dát importu",
            "Asked to check the data of an import",
        ),
    ),
    (
        "import.apply",
        words(
            "Vyžádáno provedení importu",
            "Vyžiadané vykonanie importu",
            "Asked to run an import",
        ),
    ),
    (
        "import.brand_applied",
        words(
            "Převzat vzhled importovaného obchodu",
            "Prevzatý vzhľad importovaného obchodu",
            "Took over the look of the imported shop",
        ),
    ),
    (
        "data_import.created",
        words(
            "Zahájen import z CSV:",
            "Začatý import z CSV:",
            "Started CSV import:",
        ),
    ),
    (
        "data_import.analyze",
        words(
            "Vyžádána kontrola dat importu z CSV",
            "Vyžiadaná kontrola dát importu z CSV",
            "Asked to check the data of a CSV import",
        ),
    ),
    (
        "data_import.apply",
        words(
            "Vyžádáno provedení importu z CSV",
            "Vyžiadané vykonanie importu z CSV",
            "Asked to run a CSV import",
        ),
    ),
    (
        "shop_move.created",
        words(
            "Zahájeno stěhování obchodu",
            "Začaté sťahovanie obchodu",
            "Started moving a shop here",
        ),
    ),
    (
        "shop_move.access_changed",
        words(
            "Změněn přístup do starého obchodu",
            "Zmenený prístup do starého obchodu",
            "Changed the access to the old shop",
        ),
    ),
    (
        "shop_move.read",
        words(
            "Vyžádáno načtení starého obchodu",
            "Vyžiadané načítanie starého obchodu",
            "Asked to read the old shop",
        ),
    ),
    (
        "shop_move.write",
        words(
            "Vyžádáno přestěhování dat do obchodu",
            "Vyžiadané presťahovanie dát do obchodu",
            "Asked to move the data into the shop",
        ),
    ),
    (
        "shop_move.resumed",
        words(
            "Pokračováno v zastaveném stěhování",
            "Pokračované v zastavenom sťahovaní",
            "Went on with a move that stopped",
        ),
    ),
    (
        "shop_move.cancelled",
        words(
            "Ukončeno stěhování obchodu",
            "Ukončené sťahovanie obchodu",
            "Ended a move",
        ),
    ),
    (
        "shop_move.pictures_retried",
        words(
            "Znovu vyžádány obrázky ze starého obchodu",
            "Znova vyžiadané obrázky zo starého obchodu",
            "Asked again for pictures of the old shop",
        ),
    ),
    (
        "shop_move.done",
        words(
            "Stěhování obchodu dokončeno",
            "Sťahovanie obchodu dokončené",
            "Finished moving the shop",
        ),
    ),
    (
        "data_export.created",
        words(
            "Vyžádán export všech dat obchodu",
            "Vyžiadaný export všetkých dát obchodu",
            "Asked for an export of all shop data",
        ),
    ),
    (
        "data_export.downloaded",
        words(
            "Získán odkaz ke stažení exportu všech dat obchodu",
            "Získaný odkaz na stiahnutie exportu všetkých dát obchodu",
            "Got a download link for the export of all shop data",
        ),
    ),
    (
        "ai.proposal.accepted",
        words(
            "Přijat návrh AI",
            "Prijatý návrh AI",
            "Accepted an AI suggestion",
        ),
    ),
    (
        "ai.bulk_plan.confirmed",
        words(
            "Schválena hromadná změna od asistenta",
            "Schválená hromadná zmena od asistenta",
            "Approved a bulk change by the assistant",
        ),
    ),
    (
        "ai.bulk_plan.applied",
        words(
            "Dokončena hromadná změna od asistenta",
            "Dokončená hromadná zmena od asistenta",
            "Finished a bulk change by the assistant",
        ),
    ),
    (
        "ai.settings_updated",
        words(
            "Upraveno nastavení AI",
            "Upravené nastavenie AI",
            "Changed the AI settings",
        ),
    ),
    (
        "ai.glossary.updated",
        words(
            "Upraven glosář pro AI",
            "Upravený glosár pre AI",
            "Changed the AI glossary",
        ),
    ),
    (
        "ai.quota.set",
        words(
            "Změněn měsíční limit AI",
            "Zmenený mesačný limit AI",
            "Changed the monthly AI limit",
        ),
    ),
    (
        "home.published",
        words(
            "Zveřejněna úvodní stránka",
            "Zverejnená úvodná stránka",
            "Published the home page",
        ),
    ),
    (
        "home.restored",
        words(
            "Vrácena starší úvodní stránka",
            "Vrátená staršia úvodná stránka",
            "Put back an earlier home page",
        ),
    ),
    (
        "look.published",
        words(
            "Zveřejněny barvy, písma a zaoblení",
            "Zverejnené farby, písma a zaoblenie",
            "Published colours, fonts and corners",
        ),
    ),
    (
        "look.restored",
        words(
            "Vráceny starší barvy, písma a zaoblení",
            "Vrátené staršie farby, písma a zaoblenie",
            "Put back earlier colours, fonts and corners",
        ),
    ),
    (
        "payment_exception.exported",
        words(
            "Stažena tabulka platebních výjimek",
            "Stiahnutá tabuľka platobných výnimiek",
            "Downloaded a table of payment exceptions",
        ),
    ),
    (
        "archived_order.exported",
        words(
            "Stažena tabulka archivovaných objednávek",
            "Stiahnutá tabuľka archivovaných objednávok",
            "Downloaded a table of archived orders",
        ),
    ),
    (
        "email.exported",
        words(
            "Stažena tabulka e-mailů",
            "Stiahnutá tabuľka e-mailov",
            "Downloaded a table of emails",
        ),
    ),
    (
        "activity.exported",
        words(
            "Stažena historie změn",
            "Stiahnutá história zmien",
            "Downloaded the activity log",
        ),
    ),
];

pub(super) const ARTICLES: &[(&str, Words)] = &[
    (
        "page.created",
        words("Vytvořen článek", "Vytvorený článok", "Created article"),
    ),
    (
        "page.updated",
        words("Upraven článek", "Upravený článok", "Changed article"),
    ),
    (
        "page.deleted",
        words("Smazán článek", "Zmazaný článok", "Deleted article"),
    ),
];

pub(super) const PROVIDERS: &[(&str, Words)] = &[
    (
        "carrier_account.updated",
        words(
            "Upraveno propojení s platební bránou",
            "Upravené prepojenie s platobnou bránou",
            "Changed the connection to payment provider",
        ),
    ),
    (
        "carrier_account.removed",
        words(
            "Zrušeno propojení s platební bránou",
            "Zrušené prepojenie s platobnou bránou",
            "Removed the connection to payment provider",
        ),
    ),
    (
        "carrier_account.switched_on",
        words(
            "Zapnuta platební brána",
            "Zapnutá platobná brána",
            "Switched on payment provider",
        ),
    ),
    (
        "carrier_account.switched_off",
        words(
            "Vypnuta platební brána",
            "Vypnutá platobná brána",
            "Switched off payment provider",
        ),
    ),
];

pub(super) const DELETED: Words =
    words("(mezitím smazáno)", "(medzitým zmazané)", "(deleted since)");
pub(super) const VERSION: Words = words(
    "verze {{number}}",
    "verzia {{number}}",
    "version {{number}}",
);

pub(super) const AD_PLATFORMS: &[(&str, Words)] = &[
    (
        "meta",
        words(
            "Meta (Facebook, Instagram)",
            "Meta (Facebook, Instagram)",
            "Meta (Facebook, Instagram)",
        ),
    ),
    (
        "ga4",
        words(
            "Google Analytics 4",
            "Google Analytics 4",
            "Google Analytics 4",
        ),
    ),
    (
        "google_ads",
        words("Google Ads", "Google Ads", "Google Ads"),
    ),
    (
        "sklik",
        words("Sklik (Seznam)", "Sklik (Seznam)", "Sklik (Seznam)"),
    ),
];

pub(super) const FLOWS: &[(&str, Words)] = &[
    (
        "abandoned_cart",
        words("Opuštěný košík", "Opustený košík", "Abandoned cart"),
    ),
    (
        "watchdog",
        words(
            "Hlídání skladu a ceny",
            "Stráženie skladu a ceny",
            "Stock and price alerts",
        ),
    ),
    (
        "review_invite",
        words(
            "Žádost o recenzi",
            "Žiadosť o recenziu",
            "Review invitation",
        ),
    ),
];

pub(super) const CONNECTIONS: &[(&str, Words)] = &[
    (
        "packeta",
        words("Zásilkovna (Packeta)", "Packeta", "Packeta"),
    ),
    ("ppl", words("PPL", "PPL", "PPL")),
    ("gls", words("GLS", "GLS", "GLS")),
    ("inpost", words("InPost", "InPost", "InPost")),
    ("dpd_cz", words("DPD", "DPD", "DPD")),
    ("balikovna", words("Balíkovna", "Balíkovna", "Balíkovna")),
    ("payu", words("PayU", "PayU", "PayU")),
    ("tatrapay", words("TatraPay", "TatraPay", "TatraPay")),
    ("paypal", words("PayPal", "PayPal", "PayPal")),
    ("besteron", words("Besteron", "Besteron", "Besteron")),
    ("gopay", words("GoPay", "GoPay", "GoPay")),
];

pub(super) const IMPORTS: &[(&str, Words)] = &[
    ("customers", words("Zákazníci", "Zákazníci", "Customers")),
    (
        "orders",
        words("Staré objednávky", "Staré objednávky", "Old orders"),
    ),
    (
        "subscribers",
        words(
            "Odběratelé newsletteru",
            "Odberatelia newslettera",
            "Newsletter subscribers",
        ),
    ),
];

pub(super) const IMPORT_SOURCES: &[(&str, Words)] = &[
    ("heureka", words("Heureka", "Heureka", "Heureka")),
    (
        "google",
        words("Google Merchant", "Google Merchant", "Google Merchant"),
    ),
];
