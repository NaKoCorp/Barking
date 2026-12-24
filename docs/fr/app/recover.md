---
title: Restaurer sur un nouvel iPhone
description: Retrouver votre identité Barking sur un iPhone neuf ou réinitialisé grâce à vos 24 mots, et ce qui revient avec elle.
---

Votre identité tient dans votre phrase de récupération. Avec les 24 mots, un nouvel iPhone redevient vous. Votre historique de messages, lui, ne revient pas : il n'existe que sur vos appareils.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

> [!TIP]
> Si vous avez encore un autre appareil lié, liez plutôt le nouvel iPhone depuis celui-ci : vous gardez vos contacts, et pouvez emporter votre historique. Voir [Appareils](devices.md#lier-un-nouvel-appareil).

## Restaurer avec vos 24 mots

![Restaurer avec 24 mots : ce qui revient et ce qui ne revient pas, puis 24 champs numérotés](../../assets/screens/fr/recover-light.png)

1. **Sur l'écran d'accueil, touchez J'ai déjà une identité, puis Je n'ai que mes 24 mots.**
2. **Saisissez vos mots.** Tapez-les dans les 24 champs, dans l'ordre. Un mot absent de la liste de mots est signalé. Si la phrase est dans le presse-papiers, **Coller les 24 mots** remplit les champs et vide le presse-papiers.
3. **Vérifiez le nom de l'appareil.** **Nom de cet appareil** est ce que verront vos autres appareils et vos contacts.
4. **Touchez Restaurer.** Le bouton compte les mots qui figurent dans la liste de mots, par exemple **Restaurer (24/24)**, et les petites marques juste au-dessus se remplissent avec eux. Si les mots ne correspondent à aucune identité, l'app vous le dit : reprenez votre copie.

## Ce qui revient

L'écran le dit avant la saisie : votre identité revient, vos contacts aussi si vous aviez activé leur sauvegarde, votre historique de messages non.

L'app cherche ensuite une sauvegarde des contacts sur les nœuds (voir [Sauvegarde des contacts](settings.md#sauvegarde-des-contacts)). Si aucun ne répond, elle essaie les relais de la [liste de secours](network.md#liste-de-secours), et affiche entre-temps **Recherche d'autres relais…** (cette version ne fait encore confiance à aucun signataire et saute cette étape). Elle dit enfin ce qu'elle a trouvé :

- Contacts retrouvés : vos contacts reviennent, et Barking leur envoie votre nouvelle carte. **Continuer** ouvre l'app.
- Pas de sauvegarde : vos contacts n'étaient pas sauvegardés. Ceux qui vous écrivent arriveront dans Invitations ; ajoutez les autres avec leur code. **Ajouter un contact** ou **Plus tard**.
- Les nœuds n'ont pas répondu, ou la sauvegarde n'a pas pu être ouverte : rien n'est perdu. **Réessayer**, ou **Continuer sans** et réessayer plus tard depuis Réglages › Sauvegarde des contacts.
- Votre identité est encore verrouillée, parce que Face ID a été annulé par exemple : Barking en a besoin pour chercher la sauvegarde. **Réessayer** la redemande ; **Continuer sans** remet la recherche à plus tard, dans Réglages › Sauvegarde des contacts.

Dans tous les cas, votre historique de messages ne revient pas. Sans sauvegarde, vos contacts peuvent encore vous joindre : leurs messages arrivent en copie de secours (voir [Réglages](settings.md#clé-de-secours-et-identité)).

## Quand les anciennes données sont illisibles

Si cet iPhone a été restauré à partir de la sauvegarde d'un autre iPhone, Barking ne peut pas lire les données qu'il y trouve, et affiche **Barking n'a pas pu ouvrir tes données**. Il propose **Lier à un appareil existant** et **Restaurer avec 24 mots**. L'un comme l'autre efface d'abord les données illisibles, une fois que vous avez confirmé avec **Effacer et continuer**.

## Pour la suite

- [Premiers pas](get-started.md) : garder votre phrase en lieu sûr.
- [Aide](help.md).
