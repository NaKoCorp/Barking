---
title: Identité
description: Créer une identité, la restaurer à partir de ses 24 mots, afficher votre empreinte et votre carte de contact en ligne de commande.
---

Une identité, c'est ce par quoi vos contacts vous reconnaissent : une clé racine, tirée d'une phrase de récupération de 24 mots, et son empreinte. Cette page présente les quatre commandes qui la créent et l'affichent. Pour le sens de chaque terme, voir [Concepts](../start/concepts.md#identité).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Créer une identité

```sh
barking init --name laptop
```

`--name` nomme cet appareil (`laptop`, `desktop`, `server`). Ce nom figure dans le certificat que votre clé racine signe pour l'appareil, donc dans la liste d'appareils que reçoivent vos contacts. Ce n'est pas votre nom affiché.

`init` demande deux fois une phrase de passe. Celle-ci chiffre la base de données locale : la clé en est dérivée avec Argon2id (64 Mio, 3 passes) et un sel aléatoire de 16 octets. Une phrase de passe oubliée ne se récupère pas ; la phrase de récupération restaure l'identité, pas la base.

`init` calcule ensuite le timbre de votre identité et affiche pendant ce temps `Preparing your identity (about a minute)...`. Le timbre est une preuve de travail, coûteuse en mémoire, que porte votre carte : une carte sans timbre est refusée, si bien que chaque nouvelle identité coûte une minute de calcul. `recover` le calcule de nouveau.

```text
Identity created.
Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q

Recovery phrase (24 words):
<24 mots>

Write it down offline: it alone lets you recover your identity.
```

> [!IMPORTANT]
> La phrase de récupération s'affiche une fois, et plus jamais. Qui la détient détient votre identité. Notez-la sur papier, pas dans un fichier ni dans un gestionnaire de mots de passe synchronisé avec un cloud auquel vous ne faites pas confiance.

`init` refuse d'écraser une identité existante : `An identity already exists in <dossier>: nothing was modified`. Pour garder plusieurs identités, donnez à chacune son répertoire avec `--home`.

Quand `init` crée le répertoire de données, il lui donne les droits `0700`. Si le répertoire existe déjà et que d'autres utilisateurs peuvent le lire, `init` vous invite à le restreindre (`chmod 700`). Voir [Répertoire de données](reference.md#répertoire-de-données).

## Restaurer une identité

`recover` reconstruit l'identité à partir de sa phrase, lue sur l'entrée standard, dans un nouveau répertoire de données :

```sh
barking --home ~/.barking recover --name new-laptop
```

Tapez ou collez les 24 mots, puis terminez la saisie (Ctrl-D). La commande demande ensuite une nouvelle phrase de passe, deux fois.

```text
Identity recovered.
Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
Contacts are not restored: add them again.
```

L'empreinte est la même qu'avant : vos contacts vous reconnaissent toujours. Ce que la phrase ne ramène pas :

- **Les contacts.** Ajoutez-les à nouveau à partir de leur carte ([Contacts](contacts.md)).
- **Les messages.** L'historique reste sur les appareils qui l'avaient.

Si un mot est faux ou mal orthographié, la commande s'arrête avec `Invalid recovery phrase`. Seul le fichier de sel reste dans le répertoire, et vous pouvez relancer `recover`.

> [!TIP]
> Si l'un de vos appareils fonctionne encore, lier un nouvel appareil à celui-ci conserve les contacts et, si vous le demandez, l'historique. Voir [Appareils](devices.md).

## Afficher votre empreinte

```sh
barking whoami
```

```text
75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
```

L'empreinte est un condensé de votre clé racine publique, en base32 par groupes de quatre. C'est elle que vos contacts voient dans leurs demandes et leurs listes.

## Afficher votre carte de contact

```sh
barking card --display-name Alice
```

La carte tient sur une ligne de texte qui commence par `barking3:`. Donnez-la aux personnes qui doivent pouvoir vous écrire : par message, par e-mail, sous forme de QR code que vous générez vous-même, ou sur papier. Elle ne contient aucune clé privée.

`--display-name` est le nom que vous présentez à vos contacts. Il est obligatoire, il est enregistré, et il figure dans les invitations que vous enverrez ensuite. Lancez `card` une fois avec votre nom avant d'ajouter votre premier contact ; sinon vos invitations portent un nom vide.

La carte liste aussi vos appareils et, après quelques synchronisations, jusqu'à trois relais par lesquels vos contacts peuvent rejoindre le réseau. Réaffichez-la après avoir lié un appareil ou quand vos relais changent. Un contact qui vous connaît déjà reçoit tout seul les mises à jour de votre liste d'appareils ; la carte compte pour les nouveaux contacts.

Les clés qu'une carte porte pour ouvrir une première session changent tous les 7 jours, à chaque `barking sync`, et une carte de plus de 37 jours est refusée pour un premier contact. Affichez une carte récente pour chaque nouveau contact plutôt que d'en réutiliser une ancienne. Les cartes des versions antérieures à `barking3:` sont refusées.

## Pour la suite

- [Contacts](contacts.md), pour ajouter quelqu'un à partir de sa carte.
- [Référence](reference.md#barking-init) pour toutes les options.
