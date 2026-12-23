---
title: Premiers pas
description: Créer votre identité dans l'app iPhone, noter votre phrase de récupération, la vérifier, verrouiller votre identité, et autoriser les notifications.
---

À la première ouverture, Barking vous demande comment cet iPhone obtient une identité. Le plus souvent, vous en créez une. Si vous utilisez déjà Barking sur un autre appareil, liez plutôt cet iPhone à celui-ci : voir [Appareils](devices.md). Si vous avez perdu votre téléphone, voir [Restaurer sur un nouvel iPhone](recover.md).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

![L'écran d'accueil, avec un message en route vers trois relais, Créer mon identité et J'ai déjà une identité](../../assets/screens/fr/welcome-light.png)

## Créer votre identité

La création compte quatre étapes, dessinées en haut de chaque écran : **ton nom**, **ta phrase**, **contrôle** et **verrou**.

1. **Touchez Créer mon identité.** Si vous en avez déjà une, touchez plutôt **J'ai déjà une identité**. L'app demande alors ce qu'il vous reste : **J'ai encore mon autre appareil** lie cet iPhone à celui-ci, **Je n'ai que mes 24 mots** restaure votre identité à partir d'eux.
2. **Indiquez votre nom.** Il voyage dans votre carte de contact : vos contacts le voient, vos autres appareils aussi. Ni numéro de téléphone, ni adresse e-mail. Vous pourrez le changer dans Réglages › Mon identité.
3. **Vérifiez le nom de l'appareil.** **Nom de cet appareil** est prérempli avec le modèle de l'iPhone. Vos autres appareils l'affichent dans leur liste d'appareils liés, et vos contacts le voient sur votre page de contact. **Ce que tes contacts verront** montre les deux noms à mesure que vous les tapez.
4. **Touchez Créer mon identité.** L'app crée votre identité sur cet iPhone et affiche votre phrase de récupération.

## Noter votre phrase de récupération

Votre phrase de récupération compte 24 mots. Eux seuls permettent de retrouver votre identité sur un nouveau téléphone, et quiconque les lit peut se faire passer pour vous.

![L'écran de la phrase de récupération, avec 24 mots numérotés, la case J'ai noté les 24 mots et Continuer. Les mots appartiennent à une identité de démonstration jetable.](../../assets/screens/fr/phrase-light.png)

Les mots appartiennent à une identité de démonstration jetable.

1. **Recopiez les 24 mots sur papier, dans l'ordre.** Gardez ce papier hors ligne, en lieu sûr. Jamais dans une capture d'écran ni dans une app de notes.
2. **Faites une seconde copie si vous le souhaitez.** **Imprimer** envoie la page directement à une imprimante. **PDF chiffré** produit un PDF protégé par un mot de passe d'au moins 12 caractères ; **Proposer un mot de passe solide** en suggère un. Les deux demandent d'abord Face ID ou le code. Le PDF ne vaut que par son mot de passe : rangez le mot de passe à part du fichier.
3. **Cochez J'ai noté les 24 mots, puis touchez Continuer.** Les deux restent en bas de l'écran pendant que les mots défilent.

La phrase ne s'affiche qu'une fois : Barking ne garde pas les mots. Pendant un enregistrement de l'écran, ou quand l'app passe en arrière-plan, les mots sont masqués. Si vous faites une capture d'écran, l'app vous invite à la supprimer.

## Vérifier trois mots

L'app vous demande ensuite trois de vos mots, un par ligne, pour s'assurer que votre copie est juste.

![Vérifie trois mots : trois lignes de mots parmi lesquels choisir. Les mots appartiennent à une identité de démonstration jetable.](../../assets/screens/fr/phrase-check-light.png)

Les mots appartiennent à une identité de démonstration jetable.

- **Confirmer** valide votre choix. Si un mot est faux, l'app vous le signale : reprenez votre copie, ou touchez **Revoir les 24 mots**.
- **Plus tard** reporte la vérification. L'onglet Discussions affiche alors **Phrase de récupération non confirmée** avec **Vérifier**. L'app garde les mots en mémoire pour cette vérification jusqu'à ce qu'elle se ferme : le bandeau disparaît alors, et la vérification n'est plus possible. **Masquer ce rappel** efface tout de suite les mots de la mémoire : ils ne pourront plus jamais être affichés.

## Verrouiller votre identité

La dernière étape verrouille votre identité sur cet iPhone. Touchez **Utiliser Face ID**, **Utiliser Touch ID** ou **Utiliser le code**, selon ce que propose votre iPhone. Sans code sur l'iPhone, rien ne peut la verrouiller : l'app vous le dit, et **Continuer** passe à la suite. Voir [Réglages](settings.md) pour ce que couvre ce verrou.

**Ton identité est prête** résume ensuite ce qui a été fait : où l'identité a été créée, si vous avez contrôlé votre phrase, et comment l'identité est protégée. **Ajouter un contact** ouvre la page d'ajout, **Plus tard** ouvre l'app.

## Autoriser les notifications

Après cette dernière page, iOS demande si Barking peut envoyer des notifications. Si vous acceptez, un nouveau message peut réveiller votre iPhone, à condition que la version compilée de l'app ait un relais de push. Vous pourrez changer d'avis plus tard : voir [Notifications](notifications.md).

## Pour la suite

- [Ajoutez votre premier contact](contacts.md).
- [Vérifiez-le](verify.md) avant d'envoyer quoi que ce soit de sensible.
