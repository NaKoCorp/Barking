---
title: Réglages
description: L'onglet Réglages de l'app iPhone, avec votre nom et votre code, les médias, la sauvegarde des contacts, le verrou, l'effacement, la transparence et l'apparence.
---

L'onglet Réglages rassemble ce qui vous concerne, vous et cet iPhone, plutôt qu'une conversation. [Appareils liés](devices.md) et [Notifications](notifications.md) ont leur propre page ; **Réseau et relais** ouvre l'onglet [Réseau](network.md).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Apparence et langue

**Apparence** bascule entre **Système**, **Clair** et **Sombre**. **Langue** affiche la langue de l'app (français ou anglais) et ouvre les Réglages de l'iPhone, où vous la changez.

## Mon identité

**Mon identité** affiche votre nom, votre empreinte et votre code.

- **Modifier** change votre nom. Il voyage dans votre carte de contact : vos contacts voient le nouveau nom quand votre carte leur parvient.
- **Empreinte** vous identifie : un contact voit la même quand il vous ajoute.
- **Mon code** est le code QR qu'un contact scanne pour vous ajouter, avec **Partager mon lien** : voir [Contacts](contacts.md).

## Médias

**Médias** active les GIF, stickers, clips et mèmes de Klipy. Ils sont désactivés par défaut, et la page indique **Désactivés, Barking ne contacte jamais Klipy**. Activer **Utiliser Klipy** montre d'abord ce que reçoit Klipy : touchez **Utiliser Klipy** pour l'activer, ou **Pas maintenant** pour en rester là. La désactivation est immédiate. Lisez [ce que Klipy peut apprendre](../security/index.md#gif-stickers-clips-et-mèmes-iphone-désactivés-par-défaut) avant de l'activer.

Une fois activés, **Dans les discussions** contient deux interrupteurs, désactivés par défaut :

- **Charger automatiquement** : chaque élément d'une conversation est demandé à Klipy dès qu'il s'affiche. Désactivé, vous touchez chacun pour le charger.
- **Lire les clips avec le son** : les clips démarrent avec le son. Le bouton sonnerie/silencieux les coupe toujours.

Ces réglages s'appliquent à tous vos appareils liés. **Qui voit quoi ›** ouvre la page [Transparence](#transparence) sur le service de médias.

## Sauvegarde des contacts

Désactivée par défaut. Quand vous l'activez avec **Activer la sauvegarde**, l'app garde une copie chiffrée de votre liste de contacts sur des nœuds relais, pour qu'un téléphone restauré avec vos 24 mots retrouve vos contacts (voir [Restaurer sur un nouvel iPhone](recover.md)).

- **Sauvegardés** : vos contacts, leurs alias, les codes comparés, les blocages, et les contacts supprimés, pour qu'ils ne reviennent pas.
- **Jamais sauvegardés** : les messages, les photos, les invitations.
- **Ce que voient les nœuds** : un bloc chiffré dont la taille est arrondie (de 16 Ko à 1 Mo), l'heure de chaque écriture, le fait que ces écritures viennent de la même personne, et l'adresse IP de qui écrit. Ni votre identité, ni vos contacts.

La copie est gardée 90 jours après la dernière écriture, et s'écrit quand l'app est ouverte sur l'iPhone qui détient votre phrase. Une liste de contacts de plus de 1 Mo ne peut pas être sauvegardée. Qui a votre phrase peut lire votre liste de contacts.

**Désactiver et effacer du réseau** demande aux nœuds de l'effacer. Tant qu'ils ne l'ont pas tous fait, vos appareils affichent **En cours d'effacement** et le nombre de nœuds restants. L'app réessaie d'elle-même quand elle est ouverte sur l'iPhone qui détient votre phrase, et **Réessayer l'effacement** essaie tout de suite. Un nœud qui ne répond jamais ne peut pas confirmer : il supprime sa copie de lui-même, au plus tard 90 jours après la dernière écriture. Réactiver la sauvegarde met fin à l'effacement et écrit une nouvelle copie.

Après une restauration, **Continuer sans ta sauvegarde** n'efface rien des nœuds : ils peuvent garder l'ancienne copie chiffrée jusqu'à 90 jours. **Qui voit quoi ›** ouvre la page [Transparence](#transparence) sur les relais.

## Sécurité

![Sécurité : l'interrupteur Verrouiller Barking, Clé de secours et identité, et Effacer Barking](../../assets/screens/fr/security-light.png)

### Verrouiller Barking

Avec **Verrouiller Barking**, Face ID, Touch ID ou le code de l'iPhone ouvre l'app. **Verrouiller après** règle le moment où elle se verrouille une fois quittée : **Immédiatement**, **1 min**, **5 min** ou **1 h**. Les messages continuent d'arriver ; tant que l'app est verrouillée, les notifications indiquent seulement « Nouveau message ». Le verrou suppose un code sur l'iPhone : sans code, l'app vous demande d'abord d'en définir un.

### Clé de secours et identité

Votre identité et la clé de secours sont verrouillées derrière Face ID (ou le code) sur cet iPhone. La ligne indique si elles sont **Protégée par Face ID**, **Non protégée** (pas de code sur l'iPhone), ou **Gardée sur ton appareil admin**. Si la clé qui les verrouillait a disparu, par exemple après la suppression du code de l'iPhone, la ligne indique **Verrouillée : sa clé a disparu**, et **La verrouiller à nouveau avec tes 24 mots** les verrouille de nouveau.

La clé de secours permet à vos contacts de vous joindre après un changement de téléphone sans sauvegarde : leurs messages arrivent alors en copie de secours. Qui a votre phrase peut lire ces copies.

### Effacer Barking

**Effacer Barking** supprime tout ce qui se trouve sur cet iPhone. Maintenez le bouton appuyé 2 secondes, puis confirmez. Vos contacts ne sont pas prévenus, et il vous faudra vos 24 mots pour retrouver votre identité. Pour laisser d'abord vos autres appareils en ordre, utilisez **Déconnecter cet appareil** dans [Appareils liés](devices.md#déconnecter-cet-appareil).

## Contacts bloqués

**Contacts bloqués** liste les personnes que vous avez bloquées. Les messages d'un contact bloqué sont écartés sans être affichés, et rien ne lui est envoyé. Il n'est pas prévenu, mais ses messages restent marqués comme non distribués de son côté. **Débloquer** annule le blocage.

## Transparence

**Transparence** montre ce que ce téléphone a fait, et qui a pu le voir. Rien de tout cela ne quitte cet iPhone.

![Transparence : la carte Qui voit quoi, ses sept points dont le service de médias, Apple et le relais de réveil éteints, et la fiche des relais, avec ce qu'ils voient, ne voient pas et peuvent deviner](../../assets/screens/fr/transparency-light.png)

- **Qui voit quoi** : une carte de sept points : vous, les relais, votre contact, le relais de réveil, Apple, le service de médias et le [guichet d'admission](../server/admission.md#ce-que-voit-le-guichet) de NakoCorp. Touchez-en un pour lire ce qu'il voit, ne voit pas, peut deviner et garde. Un point que vous avez désactivé est pâle et marqué **éteint** ; si son réglage n'a pas pu être lu, il est marqué **indisponible**. La fiche des relais dit aussi ce que voit GitHub quand l'app télécharge la [liste de secours](network.md#liste-de-secours). Aux plus grandes tailles de texte, les sept fiches remplacent la carte.
- **Où sont mes données** : une base chiffrée sur cet iPhone (SQLCipher), sa clé protégée par le Secure Enclave ou par le trousseau, rien en clair sur les nœuds, et le journal gardé 30 jours.
- **Réveils** : voir [Notifications](notifications.md#qui-voit-quoi).
- **Journal** : chaque événement, comme un paquet scellé, déposé ou relevé, avec ce qu'un relais a pu en voir. **Clés et appareils** ne garde que les changements de clé, les appareils ajoutés ou retirés et les messages illisibles : les événements à surveiller en priorité. Un jour où l'app a contacté le site de la [liste de secours](network.md#liste-de-secours) indique aussi combien de fois.

## Licences

**Licences** liste les données et la police fournies avec l'app : la base d'adresses IP de DB-IP (CC BY 4.0), qui sert à vérifier où tournent les relais, et la police Fira Code.

## Pour la suite

- [Restaurer sur un nouvel iPhone](recover.md).
- [Sécurité](../security/index.md) : comment Barking protège vos données.
