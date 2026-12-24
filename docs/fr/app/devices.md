---
title: Appareils
description: Utiliser une identité sur plusieurs iPhone, lier un nouvel appareil par codes QR et fichier, transmettre le rôle d'administrateur, retirer un appareil.
---

Une identité peut compter jusqu'à huit appareils. Chaque appareil a ses propres clés, et vos appareils se tiennent à jour entre eux : messages envoyés, contacts, blocages, marques de vérification, liste des appareils. Vos contacts écrivent à tous.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

Réglages › Appareils liés liste vos appareils, avec les étiquettes **cet appareil** et **admin** et la date d'ajout de chacun, et indique combien des 8 places vous occupez.

![Appareils liés : cet iPhone, étiqueté cet appareil et admin, 1 appareil sur 8, Lier un nouvel appareil et Déconnecter cet appareil](../../assets/screens/fr/linked-devices-light.png)

## L'appareil administrateur

L'appareil sur lequel vous avez créé ou restauré votre identité détient la clé racine : c'est l'**admin**. Lui seul peut lier un nouvel appareil, en retirer un, ou transmettre ce rôle. Sur les autres appareils, Appareils liés indique **Seul ton appareil administrateur peut en lier de nouveaux**.

## Lier un nouvel appareil

Il vous faut les deux appareils sous la main. L'échange se déroule ainsi : offre, demande, acceptation, puis un fichier qui termine la liaison. Sur les deux téléphones, une ligne de trois arrêts dit où vous en êtes : **1er code**, **2e code**, **fichier**. Chaque consigne indique le téléphone concerné.

<!-- figure: link-device -->

1. **Sur l'appareil administrateur, ouvrez Réglages › Appareils liés › Lier un nouvel appareil.** Il affiche un code, valable 10 minutes et utilisable une seule fois.
2. **Sur le nouvel iPhone, touchez J'ai déjà une identité sur l'écran d'accueil, puis J'ai encore mon autre appareil.** Donnez un nom à l'appareil, puis scannez le code de l'appareil administrateur. Le nouvel iPhone affiche alors son propre code.
3. **Sur l'appareil administrateur, touchez Scanner le code du nouvel appareil** et scannez-le.
4. **Confirmez la liaison.** L'appareil administrateur demande **Lier** suivi du nom du nouvel appareil. Cochez **Transférer l'historique chiffré** pour emporter vos messages, puis touchez **Lier**.
5. **Envoyez le fichier de liaison.** Touchez **Envoyer le fichier de liaison** et transmettez le fichier `.barkinglink` au nouvel appareil par un canal que vous contrôlez : AirDrop entre vos propres appareils, par exemple. Le fichier sert une seule fois, pendant un jour. Sur le nouvel appareil, le fichier s'ouvre dans Barking, ou touchez **Ouvrir le fichier de liaison**.
6. **Sur le nouvel iPhone, lisez ce qui est prêt.** La dernière page dit ce qui s'y trouve : votre identité, vos contacts et, si vous avez emporté l'historique, des messages de votre autre appareil. **Ajouter un contact** ou **Plus tard** ouvre l'app ; l'iPhone peut alors demander l'autorisation d'envoyer des notifications.

![Lier un appareil : trois arrêts, 1er code, 2e code et fichier, puis ce qu'il faut faire sur le nouvel appareil, le code de liaison et le temps qui lui reste, et la suite sur celui-ci](../../assets/screens/fr/link-device-light.png)

Le fichier de liaison contient vos contacts et, avec l'historique, vos messages, chiffrés avec un secret issu du premier code. Ne l'envoyez ni par e-mail ni par un dossier dans le cloud. Une fois la liaison faite, vos contacts reçoivent votre nouvelle liste d'appareils et écrivent aussi au nouvel appareil.

En cas de problème, l'app dit pourquoi et propose **Recommencer** : le code a expiré (**Cette offre a expiré.**), il a déjà servi (**Cette offre a déjà servi.**), ou les deux codes ne vont pas ensemble (**Ces codes ne vont pas ensemble.**).

## Transmettre le rôle d'administrateur

Sur l'appareil administrateur, **Rendre administrateur**, à côté d'un autre appareil, lui transmet la clé racine. Cet appareil perd la clé d'administration une fois que l'autre l'a reçue ; d'ici là, l'appareil affiche **Transfert en cours**. La sauvegarde de vos contacts suit le rôle : un effacement inachevé se poursuit depuis le nouvel appareil administrateur.

## Retirer un appareil

Sur l'appareil administrateur, **Retirer**, à côté d'un appareil, l'enlève de votre liste. Il ne reçoit plus vos messages et n'en envoie plus. Un appareil retiré peut encore lire ce qu'il contient, mais plus envoyer : il affiche **Cet appareil a été retiré de ton compte**, avec **Réinitialiser cet appareil**, qui efface ses discussions et son historique. Vous pouvez ensuite le lier à nouveau.

## Déconnecter cet appareil

**Déconnecter cet appareil** demande d'abord confirmation, puis dépend de l'appareil :

- **Il n'est pas administrateur** : vos autres appareils le retirent, puis tout ce qui se trouve sur cet iPhone est effacé.
- **Il est administrateur, avec d'autres appareils** : vous choisissez le prochain administrateur (**Choisir le prochain administrateur**). Celui-ci reçoit la clé d'administration et retire cet appareil, puis tout ce qui se trouve sur cet iPhone est effacé. Si la transmission n'aboutit pas, rien n'est effacé et cet appareil reste administrateur.
- **Il est administrateur, et seul** : tout ce qui se trouve sur cet iPhone est effacé. Vos contacts ne sont pas prévenus. Il vous faudra vos 24 mots pour retrouver votre identité.

## En ligne de commande

Le client en ligne de commande lie les appareils avec quatre fichiers au lieu de codes : voir [Appareils](../cli/devices.md) dans la section ligne de commande.

## Pour la suite

- [Restaurer sur un nouvel iPhone](recover.md), quand vous n'avez pas d'autre appareil.
- [Sécurité](../security/index.md#vos-appareils) : ce que contient chaque appareil.
