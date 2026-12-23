---
title: Vérifier un contact
description: Comparer le code de sécurité avec un contact dans l'app iPhone, le marquer comme vérifié, et que faire si les chiffres diffèrent ou si une clé change.
---

Une carte scannée ou reçue par lien pourrait, en théorie, appartenir à quelqu'un d'autre : une personne placée entre vous, qui transmet vos messages en les lisant au passage. Le code de sécurité écarte ce risque. Il est calculé à partir de vos deux empreintes : il n'est identique sur les deux téléphones que si chacun détient la vraie carte de l'autre.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Comparer le code

1. **Ouvrez la page du contact.** Touchez le nom en haut de la conversation, ou le contact dans l'onglet Contacts. Juste après un ajout, l'app l'ouvre pour vous.
2. **Lisez les chiffres à voix haute, ensemble.** En personne, ou lors d'un appel de confiance : une voix que vous reconnaissez. Le code compte 12 groupes de 5 chiffres, les mêmes sur les deux téléphones.
3. **Touchez Les chiffres sont identiques si chaque groupe concorde.** Le contact est marqué **Vérifié**.

![Compare avec Sam : un petit dessin du code sur deux iPhone, puis le code de sécurité en groupes de chiffres, avec Les chiffres sont identiques et Ils ne correspondent pas](../../assets/screens/fr/safety-code-light.png)

Le même code s'affiche sur tous vos appareils liés, et la marque vérifiée les suit : une seule vérification, sur un seul appareil, suffit.

Tant que vous n'avez pas vérifié un contact, sa conversation affiche **Le contact Sam n'est pas vérifié** avec **Vérifier maintenant**. Les messages sont chiffrés de bout en bout dans tous les cas ; la vérification vous dit qui tient l'autre bout.

## Si les chiffres diffèrent

Touchez **Ils ne correspondent pas**. L'app vous dit quoi faire : n'envoyez encore rien de sensible, et comparez à nouveau en personne ou lors d'un appel de confiance. Si les codes diffèrent toujours après une seconde lecture attentive, la carte que vous avez ajoutée n'est pas celle que détient votre contact : redemandez-lui son code, en personne.

## Si une clé change

Si l'app constate un changement de clé chez un contact, sa conversation affiche **La clé de Sam a changé** avec **Compare à nouveau ton code de sécurité**, jusqu'à ce que vous le vérifiiez. Comparez le code avant de continuer. Un contact qui change d'appareil ou en ajoute un ne change pas le code : la conversation affiche alors une ligne comme **Sam a changé d'appareil**, pour information.

Pour retirer la marque d'un contact, ouvrez sa page et touchez **Retirer la marque vérifiée**.

## Pour la suite

- [Messages](messages.md).
- [Sécurité](../security/index.md#contacts) : ce contre quoi protège le code de sécurité.
